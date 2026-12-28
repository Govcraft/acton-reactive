#!/usr/bin/env python3
"""Measure Acton's v10 Tokio release and the current checkout with one harness."""

import argparse
import csv
import hashlib
import io
import json
import math
import os
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
from datetime import UTC, datetime
from pathlib import Path
from statistics import median

ROOT = Path(__file__).resolve().parents[2]
TAG = "acton-reactive-v10.0.0"
SUITE = Path("acton-reactive/benches/scheduler")
VERSIONS = ("v10", "v11")
WORKLOADS = {
    "ask",
    "broadcast",
    "channel",
    "parallel",
    "relay_ask",
    "round_robin",
    "send",
    "spawn_join",
    "start_stop",
    "yield",
}


def output(*command, cwd=ROOT):
    return subprocess.check_output(command, text=True, cwd=cwd).strip()


def packages(directory):
    lock = tomllib.loads((directory / "Cargo.lock").read_text())
    return {(p["name"], p["version"]) for p in lock["package"]}


def prepare_release(directory):
    archive = subprocess.check_output(
        [
            "git",
            "archive",
            TAG,
            "--",
            "Cargo.toml",
            "Cargo.lock",
            "acton-reactive",
            "acton-macro",
            "acton-test",
            "acton-test-macro",
        ],
        cwd=ROOT,
    )
    with tarfile.open(fileobj=io.BytesIO(archive)) as release:
        release.extractall(directory, filter="data")
    original = packages(directory)
    criterion = next(v for name, v in packages(ROOT) if name == "criterion")
    subprocess.run(
        [
            "cargo",
            "add",
            "--dev",
            "--no-default-features",
            "--features",
            "cargo_bench_support",
            "-p",
            "acton-reactive",
            f"criterion@={criterion}",
        ],
        cwd=directory,
        check=True,
    )
    if removed := original - packages(directory):
        raise RuntimeError(f"Original release dependencies changed: {removed}")
    shutil.copytree(ROOT / SUITE, directory / SUITE)
    shutil.copyfile(
        Path(__file__).with_name("tokio.rs"), directory / SUITE / "engine.rs"
    )
    with (directory / "acton-reactive/Cargo.toml").open("a") as manifest:
        manifest.write('\n[[bench]]\nname = "scheduler"\nharness = false\n')


def executable(directory, env):
    messages = subprocess.check_output(
        [
            "cargo",
            "bench",
            "-p",
            "acton-reactive",
            "--bench",
            "scheduler",
            "--locked",
            "--no-run",
            "--message-format=json-render-diagnostics",
        ],
        cwd=directory,
        env=env,
        text=True,
    )
    for line in messages.splitlines():
        item = json.loads(line)
        if item.get("target", {}).get("name") == "scheduler" and item.get("executable"):
            return item["executable"]
    raise RuntimeError("Missing scheduler benchmark executable")


def fingerprints(binaries):
    hashes = {}
    for version, binary in binaries.items():
        with Path(binary).open("rb") as file:
            hashes[version] = hashlib.file_digest(file, "sha256").hexdigest()
    if hashes["v10"] == hashes["v11"]:
        raise RuntimeError(
            "Identical benchmark executables. Use a fresh CARGO_TARGET_DIR."
        )
    return hashes


def measurements(directory, batches):
    result = {}
    for point in directory.glob("*/*/v*/estimates.json"):
        run = point.parent
        meta = json.loads((run / "benchmark.json").read_text())
        batch = meta["throughput"]["Elements"]
        ns = json.loads(point.read_text())["median"]["point_estimate"]
        if not (isinstance(batch, int) and batch > 0 and math.isfinite(ns) and ns > 0):
            raise RuntimeError(f"Invalid benchmark measurement in {run}")
        if batches.setdefault(meta["full_id"], batch) != batch:
            raise RuntimeError(f"Inconsistent operations per iteration in {run}")
        series = result.setdefault(meta["full_id"], {})
        if run.name in series:
            raise RuntimeError(f"Duplicate benchmark in {run}")
        series[run.name] = ns / batch
    if not result or any(set(times) != set(VERSIONS) for times in result.values()):
        raise RuntimeError(f"Incomplete benchmark pair in {directory}")
    return result


def check_workloads(groups, names):
    expected = {f"{group}/{case}" for group in groups for case in WORKLOADS}
    if missing := expected - names:
        raise RuntimeError(f"Missing benchmarks: {', '.join(sorted(missing))}")


def summarize(folder, min_improvement=None):
    metadata = json.loads((folder / "run.json").read_text())
    batches = {}
    rounds = [
        measurements(folder / f"round-{index + 1}", batches)
        for index in range(metadata["rounds"])
    ]
    if not rounds or any(r.keys() != rounds[0].keys() for r in rounds):
        raise RuntimeError("Every round must cover the same nonempty set of workloads")
    groups = {f"workers_{n}" if n else "current" for n in metadata["workers"]}
    if not groups:
        raise RuntimeError("Missing scheduler configurations")
    for group in groups:
        if not any(name.startswith(f"{group}/") for name in rounds[0]):
            raise RuntimeError(f"Missing scheduler configuration {group}")
    if min_improvement is not None:
        check_workloads(groups, rounds[0].keys())
    failures = []
    with (folder / "summary.csv").open("w", newline="") as out:
        table = csv.writer(out)
        table.writerow(
            [
                "benchmark",
                "v10_ns",
                "v11_ns",
                "time_change_pct",
                "min_pair_pct",
                "max_pair_pct",
            ]
        )
        print("Nanoseconds per operation. Negative changes mean less time.")
        print(f"{'Benchmark':28} {'v10':>10} {'v11':>10} {'Change':>8}   Paired range")
        for name in sorted(rounds[0]):
            before, after = (median(r[name][v] for r in rounds) for v in VERSIONS)
            change = 100 * (after / before - 1)
            paired = [100 * (r[name]["v11"] / r[name]["v10"] - 1) for r in rounds]
            low, high = min(paired), max(paired)
            table.writerow([name, before, after, change, low, high])
            if min_improvement is not None:
                # Compare times directly so an exact 10% improvement passes.
                limit = before * (100 - min_improvement) / 100
                if after > limit or high > 0:
                    failures.append(name)
            print(
                f"{name:28} {before:10.1f} {after:10.1f} {change:+7.1f}%   {low:+.1f}% to {high:+.1f}%"
            )
    if failures:
        raise SystemExit(
            f"Below {min_improvement:g}% median time savings or slower in at least "
            f"one pair: {', '.join(failures)}"
        )


def run(args, temp):
    folder = args.output.resolve()
    folder.mkdir(parents=True, exist_ok=False)
    print(f"Saving measurements in {folder}", flush=True)
    prepare_release(temp)
    env = os.environ.copy()
    env["CARGO_TARGET_DIR"] = str(
        Path(env.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    )
    env["RUST_LOG"] = "off"
    binaries = {"v10": executable(temp, env), "v11": executable(ROOT, env)}
    config = temp / "empty-config"
    config.mkdir()
    env.update(XDG_CONFIG_HOME=str(config), XDG_CONFIG_DIRS=str(config))
    metadata = {
        "v10": output("git", "rev-parse", f"{TAG}^{{commit}}"),
        "v11": output("git", "rev-parse", "HEAD"),
        "modified": bool(output("git", "status", "--porcelain")),
        "sha256": fingerprints(binaries),
        "rustc": output("rustc", "-Vv"),
        "cpus": sorted(os.sched_getaffinity(0))
        if hasattr(os, "sched_getaffinity")
        else None,
        "workers": args.workers,
        "rounds": args.rounds,
        "options": args.options,
    }
    (folder / "run.json").write_text(json.dumps(metadata, indent=2) + "\n")
    batches = {}
    for index in range(args.rounds):
        home = folder / f"round-{index + 1}"
        home.mkdir()
        workers = args.workers[::-1] if index % 4 >= 2 else args.workers
        env.update(
            CRITERION_HOME=str(home), ACTON_BENCH_WORKERS=",".join(map(str, workers))
        )
        for version in VERSIONS[::-1] if index % 2 else VERSIONS:
            print(
                f"Round {index + 1}/{args.rounds} {version} workers {workers}",
                flush=True,
            )
            with (home / f"{version}.log").open("w") as log:
                subprocess.run(
                    [
                        binaries[version],
                        "--bench",
                        "--save-baseline",
                        version,
                        *args.options,
                    ],
                    cwd=ROOT,
                    env=env,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    check=True,
                )
        measurements(home, batches)
        if fingerprints(binaries) != metadata["sha256"]:
            raise RuntimeError("A benchmark executable changed during the run")
    summarize(folder, args.min_improvement)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    now = datetime.now(UTC).strftime("%Y%m%dT%H%M%SZ")
    parser.add_argument(
        "--output",
        type=Path,
        # Beside the checkout, where `cargo clean` cannot delete the results.
        default=ROOT.parent / "acton-reactive-benchmarks" / f"comparison-{now}",
        help="A new directory for the measurements (default: %(default)s)",
    )
    parser.add_argument("--rounds", type=int, default=4)
    parser.add_argument("--workers", type=int, nargs="+", default=[4, 0])
    parser.add_argument(
        "--summarize", type=Path, help="Read completed rounds without running Cargo"
    )
    parser.add_argument(
        "--quick", action="store_true", help="Use shorter pilot measurements"
    )
    parser.add_argument(
        "--min-improvement",
        type=float,
        metavar="PCT",
        help="Require at least PCT less median time in every case and no slower pairs",
    )
    args = parser.parse_args()
    if args.min_improvement is not None and not 0 <= args.min_improvement < 100:
        parser.error("--min-improvement must be at least 0 and below 100")
    if args.summarize:
        summarize(args.summarize, args.min_improvement)
        return
    if (
        args.rounds < 1
        or min(args.workers) < 0
        or len(set(args.workers)) != len(args.workers)
    ):
        parser.error("use positive rounds and distinct nonnegative worker counts")
    args.options = (
        ["--sample-size", "10", "--warm-up-time", "0.2", "--measurement-time", "0.5"]
        if args.quick
        else []
    )
    with tempfile.TemporaryDirectory(prefix="acton-baseline-") as directory:
        run(args, Path(directory))


if __name__ == "__main__":
    main()
