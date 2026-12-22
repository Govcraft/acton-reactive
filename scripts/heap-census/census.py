"""Run the heap workloads serially. Each process produces one DHAT profile."""

import argparse
import csv
import hashlib
import io
import json
import os
import subprocess
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
COUNTS = {
    "systems": 64,
    "subscribed": 64,
    "roots": 1024,
    "roots_stopped": 1024,
    "roots_survivor": 1024,
    "wide": 1024,
    "hooked": 1024,
    "shared": 1024,
    "supervised": 1024,
    "watched": 1024,
    "families": 256,
    "find_small": 4096,
    "find_wide": 4096,
    "lifecycle": 512,
    "clone": 16384,
    "send": 2048,
    "send_warm": 2048,
    "send_only": 2048,
    "send_16": 2048,
    "send_128": 2048,
    "read_sync": 2048,
    "read_ready": 2048,
    "read_async": 2048,
    "read_warm": 2048,
    "read_yield": 2048,
    "read_delayed": 2048,
    "ask": 1024,
    "ask_bytes": 512,
    "relay": 1024,
    "broadcast": 128,
    "broadcast_warm": 128,
    "publish": 128,
    "subscriptions": 256,
    "spawn": 2048,
    "tasks": 2048,
    "tasks_joined": 2048,
    "tokens_flat": 2048,
    "tokens_deep": 2048,
    "channel": 2048,
}


def build():
    result = subprocess.check_output(
        [
            "cargo",
            "build",
            "--locked",
            "--release",
            "--message-format=json-render-diagnostics",
        ],
        cwd=HERE,
        # User-level Cargo profiles can override the manifest and discard
        # every allocation stack. Keep the symbols for this executable.
        env=dict(
            os.environ,
            CARGO_PROFILE_RELEASE_STRIP="false",
            CARGO_PROFILE_RELEASE_DEBUG="1",
        ),
        text=True,
    )
    for message in map(json.loads, result.splitlines()):
        if (
            message["reason"] == "compiler-artifact"
            and message["target"]["name"] == "acton-heap-census"
        ):
            return Path(message["executable"])
    raise RuntimeError("Could not locate the heap census binary")


def collect(binary, case, count, output, shutdown, env):
    profile = output / (case + ("-shutdown" if shutdown else "") + ".json")
    cmd = [binary, case, str(count), profile]
    if shutdown:
        cmd.append("--shutdown")
    with profile.with_suffix(".log").open("w") as log:
        proc = subprocess.run(
            cmd, env=env, stdout=subprocess.PIPE, stderr=log, text=True, check=True
        )
    (row,) = csv.DictReader(io.StringIO(proc.stdout))
    units = count * (8 if case in ("broadcast", "broadcast_warm", "publish") else 1)
    if row["case"] != case or int(row["units"]) != units:
        raise ValueError(f"Unexpected sample for {case}")
    points = json.loads(profile.read_text())["pps"]
    if points and not any(point["fs"] for point in points):
        raise ValueError(
            f"{profile.name} has no stack frames. Build with symbols enabled."
        )
    # A shutdown profile includes the application's teardown. Its final
    # snapshot is later than the normal profile's live snapshot.
    end = "after" if shutdown else "live"
    keys = {"eb": end + "_bytes", "ebk": end + "_blocks"}
    if not shutdown:
        keys.update(tb="total_bytes", tbk="total_blocks")
    for key, column in keys.items():
        if sum(point[key] for point in points) != int(row[column]):
            raise ValueError(f"{profile.name} and the counters disagree on {column}")
    return row


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "output", type=Path, help="a new directory for CSV and profiles"
    )
    parser.add_argument(
        "--binary", type=Path, help="reuse a previously built executable"
    )
    parser.add_argument("--cases", nargs="+", choices=COUNTS, default=list(COUNTS))
    parser.add_argument(
        "--scale", type=int, default=1, help="multiply operation counts"
    )
    parser.add_argument("--shutdown", action="store_true", help="also trace teardown")
    args = parser.parse_args()
    if args.scale < 1 or len(set(args.cases)) != len(args.cases):
        parser.error("use a positive scale and list each case at most once")
    binary = (args.binary or build()).resolve(strict=True)
    args.output.mkdir(parents=True)
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    (args.output / "binary.sha256").write_text(f"{digest}  {binary.name}\n")
    print(
        f"{'case':12} {'units':>8} {'allocs/unit':>13} {'bytes/unit':>12} {'live/unit':>11} {'after (B)':>12}"
    )
    with tempfile.TemporaryDirectory() as config:
        env = dict(
            os.environ, XDG_CONFIG_HOME=config, XDG_CONFIG_DIRS=config, RUST_LOG="off"
        )
        with (args.output / "summary.csv").open("w", newline="") as summary:
            writer = None
            for case in args.cases:
                count = COUNTS[case] * args.scale
                row = collect(binary, case, count, args.output, False, env)
                if args.shutdown:
                    late = collect(binary, case, count, args.output, True, env)
                    for key in ("after_blocks", "after_bytes"):
                        row[key] = late[key]
                if writer is None:
                    writer = csv.DictWriter(summary, fieldnames=row.keys())
                    writer.writeheader()
                writer.writerow(row)
                summary.flush()
                n = int(row["units"])
                print(
                    f"{case:12} {n:8} {int(row['total_blocks']) / n:13.4f}"
                    f" {int(row['total_bytes']) / n:12.2f} {int(row['live_bytes']) / n:11.2f}"
                    f" {row['after_bytes']:>12}",
                    flush=True,
                )


if __name__ == "__main__":
    main()
