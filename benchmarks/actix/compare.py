#!/usr/bin/env python3
"""Run both frameworks in alternating processes and summarise the results.

Usage: compare.py <binary> <output.json> [--rounds N] [--seconds S] [--only a,b]

Each round runs every workload once per framework, in a fresh process, and
swaps which framework goes first. Reports the median, and a 95% bootstrap
interval for the ratio Actix / Acton. Above 1 means Acton is faster.
"""
import argparse, json, random, statistics, subprocess

# workload, workers, fixed operation count (None: fill --seconds). A pair is
# (acton, actix), for a workload where one side needs far fewer to fill it.
CELLS = [
    ("ask", 0, None), ("tell", 0, None), ("tell_large", 0, None),
    ("burst", 0, 1_000_000), ("ring", 0, None), ("lifecycle", 0, 20_000),
    ("ask", 4, None), ("latency", 4, None), ("latency_idle", 4, 1_000),
    ("latency_busy", 4, (50_000, 150)), ("tell", 4, None), ("burst", 4, 1_000_000),
    ("fan_in", 4, None), ("pairs", 4, None), ("pairs_cross", 4, None),
    ("ring", 4, None), ("cpu_even", 4, 64_000), ("cpu_skewed", 4, 64_000),
    ("lifecycle", 4, 10_000), ("memory", 0, 50_000),
]
SIDES = ("acton", "actix")


def run(binary, side, workload, workers, ops):
    out = subprocess.run([binary, side, workload, str(workers), str(ops)],
                         check=True, capture_output=True, text=True, timeout=120)
    return json.loads(out.stdout)


def interval(acton, actix, draws=2_000):
    rng = random.Random(1)
    pick = lambda xs: statistics.median(rng.choices(xs, k=len(xs)))
    ratios = sorted(pick(actix) / pick(acton) for _ in range(draws))
    return ratios[int(draws * 0.025)], ratios[int(draws * 0.975)]


def main():
    args = argparse.ArgumentParser()
    args.add_argument("binary")
    args.add_argument("output")
    args.add_argument("--rounds", type=int, default=10)
    args.add_argument("--seconds", type=float, default=0.25)
    args.add_argument("--only")
    args = args.parse_args()
    only = args.only.split(",") if args.only else None
    cells = [c for c in CELLS if not only or f"{c[0]}/{c[1]}" in only]

    counts = {}
    for workload, workers, fixed in cells:
        for side in SIDES:
            ops = fixed[SIDES.index(side)] if isinstance(fixed, tuple) else fixed
            if ops is None:
                pilot = run(args.binary, side, workload, workers, 20_000)
                ops = max(int(args.seconds * 1e9 / pilot["ns_per_op"]), 6_400)
            counts[workload, workers, side] = ops

    samples = {key: [] for key in counts}
    for round_ in range(args.rounds):
        for workload, workers, _ in cells:
            for side in SIDES if round_ % 2 == 0 else SIDES[::-1]:
                key = (workload, workers, side)
                samples[key].append(run(args.binary, side, workload, workers, counts[key]))

    result = {}
    print(f"{'workload/workers':18} {'metric':16} {'acton':>10} {'actix':>10} {'ratio':>7}  95% interval")
    for workload, workers, _ in cells:
        acton, actix = (samples[workload, workers, side] for side in SIDES)
        entry = result[f"{workload}/{workers}"] = {}
        for metric in acton[0]:
            a, b = [s[metric] for s in acton], [s[metric] for s in actix]
            if not any(a) and not any(b):
                continue
            row = {"acton": statistics.median(a), "actix": statistics.median(b),
                   "acton_all": a, "actix_all": b}
            text = f"{workload + '/' + str(workers):18} {metric:16} {row['acton']:10.1f} {row['actix']:10.1f}"
            if min(a) > 0:
                row["ratio"] = row["actix"] / row["acton"]
                row["interval"] = interval(a, b)
                text += f" {row['ratio']:7.2f}  {row['interval'][0]:.2f}-{row['interval'][1]:.2f}"
            entry[metric] = row
            print(text)
    with open(args.output, "w") as out:
        json.dump(result, out, indent=1)


if __name__ == "__main__":
    main()
