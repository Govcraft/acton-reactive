#!/usr/bin/env python3
"""Run the frameworks in alternating processes and summarise the results.

Usage: compare.py <binary> <output.json> [--rounds N] [--seconds S]
                  [--only ask/0,tell/4] [--sides acton,kameo]

Each round runs every workload once per framework, in a fresh process, and
rotates which framework goes first. Reports medians, and the ratio to Acton
with a 95% bootstrap interval. Above 1 means Acton is faster or smaller.
"""
import argparse, json, random, statistics, subprocess

# workload, workers, fixed operation count (None: fill --seconds). A dict
# gives a count per framework, where one needs far fewer to fill the time.
CELLS = [
    ("ask", 0, None), ("tell", 0, None), ("tell_large", 0, None),
    ("burst", 0, 1_000_000), ("ring", 0, None), ("lifecycle", 0, 20_000),
    ("ask", 4, None), ("latency", 4, None), ("latency_idle", 4, 1_000),
    ("latency_busy", 4, {"acton": 50_000, "actix": 150, "ractor": 8_000, "kameo": 8_000}), ("tell", 4, None), ("burst", 4, 1_000_000),
    ("fan_in", 4, None), ("pairs", 4, None), ("pairs_cross", 4, None),
    ("ring", 4, None), ("cpu_even", 4, 64_000), ("cpu_skewed", 4, 64_000),
    ("lifecycle", 4, 10_000), ("memory", 0, 50_000),
]
SIDES = ("acton", "actix", "ractor", "kameo")


def run(binary, side, workload, workers, ops):
    out = subprocess.run([binary, side, workload, str(workers), str(ops)],
                         check=True, capture_output=True, text=True, timeout=120)
    return json.loads(out.stdout)


def interval(acton, other, draws=2_000):
    rng = random.Random(1)
    pick = lambda xs: statistics.median(rng.choices(xs, k=len(xs)))
    ratios = sorted(pick(other) / pick(acton) for _ in range(draws))
    return ratios[int(draws * 0.025)], ratios[int(draws * 0.975)]


def main():
    args = argparse.ArgumentParser()
    args.add_argument("binary")
    args.add_argument("output")
    args.add_argument("--rounds", type=int, default=10)
    args.add_argument("--seconds", type=float, default=0.25)
    args.add_argument("--only")
    args.add_argument("--sides", default=",".join(SIDES))
    args = args.parse_args()
    only = args.only.split(",") if args.only else None
    sides = args.sides.split(",")
    cells = [c for c in CELLS if not only or f"{c[0]}/{c[1]}" in only]

    counts = {}
    for workload, workers, fixed in cells:
        for side in sides:
            ops = fixed[side] if isinstance(fixed, dict) else fixed
            if ops is None:
                pilot = run(args.binary, side, workload, workers, 20_000)
                ops = max(int(args.seconds * 1e9 / pilot["ns_per_op"]), 6_400)
            counts[workload, workers, side] = ops

    samples = {key: [] for key in counts}
    for round_ in range(args.rounds):
        first = round_ % len(sides)
        for workload, workers, _ in cells:
            for side in sides[first:] + sides[:first]:
                key = (workload, workers, side)
                samples[key].append(run(args.binary, side, workload, workers, counts[key]))

    result = {}
    for workload, workers, _ in cells:
        name = f"{workload}/{workers}"
        cell = {side: samples[workload, workers, side] for side in sides}
        entry = result[name] = {}
        for metric in cell[sides[0]][0]:
            values = {side: [s[metric] for s in runs] for side, runs in cell.items()}
            if not any(any(v) for v in values.values()):
                continue
            row = entry[metric] = {}
            text = f"{name:15} {metric:15}"
            for side, v in values.items():
                row[side] = {"median": statistics.median(v), "all": v}
                text += f"  {side} {row[side]['median']:.1f}"
                if side != "acton" and "acton" in values and min(values["acton"]) > 0:
                    base = values["acton"]
                    low, high = interval(base, v)
                    ratio = row[side]["median"] / statistics.median(base)
                    row[side].update(ratio=ratio, interval=(low, high))
                    text += f" ({ratio:.2f}, {low:.2f}-{high:.2f})"
            print(text, flush=True)
    with open(args.output, "w") as out:
        json.dump(result, out, indent=1)


if __name__ == "__main__":
    main()
