# Compare Acton 10 on Tokio with this checkout

Run this from a checkout that has the `acton-reactive-v10.0.0` tag,
Cargo, Rust and Python 3.12 or newer. The script extracts the release in a
temporary directory, adds Criterion only to that copy's development
dependencies and verifies the release packages still have their original
versions. Both versions compile the same workload source with their
default features and Cargo's optimized bench profile. Only `engine.rs`
differs. V10 uses [the Tokio builder](tokio.rs) and the checkout, labelled v11 in the
results, uses the
[native builder](../../acton-reactive/benches/scheduler/engine.rs).

```sh
python3 scripts/criterion/compare.py
```

Use `--quick --rounds 1` for a smoke check. For recorded comparisons, leave
the machine on the same power source, avoid concurrent builds and choose a
consistent CPU set. For example, on a Linux host where CPUs 1 through 6
are comparable performance cores, use the following command.

```sh
taskset -c 1-6 python3 scripts/criterion/compare.py --output benchmark-results/scheduler-study
```

Results go to `benchmark-results` in the repository unless you pass
`--output`. Git ignores that folder, and `cargo clean` leaves it alone.
Copy results you want to keep elsewhere before you delete the checkout.

The default comparison runs four pairs. The first pair runs v10 then v11,
the second reverses that order. The last two repeat the pattern with the
runtime order reversed. `--workers 4 0` selects a four-worker runtime and
a current-thread runtime. A single background worker is `1`. Setup uses
empty XDG configuration directories. Both versions enable handler panic
protection. The timed loops run inside one `block_on` per sample.

## What each benchmark counts

| Name | One reported operation |
| --- | --- |
| `spawn_join` | Spawn and join a task from the runtime driver |
| `yield` | One cooperative yield from a running task |
| `channel` | Deliver one integer through a bounded 64-slot channel, with one acknowledgement per 2,048 items |
| `ask` | Complete one typed request and reply |
| `relay_ask` | Complete one typed request via a relay that asks another actor |
| `send` | Process one increment in a batch of 2,048 to one mailbox |
| `round_robin` | Process one increment with one sender cycling over eight mailboxes |
| `parallel` | Process one increment with eight tasks, each writing to its own actor |
| `broadcast` | Deliver to one subscriber in a batch of 128 publications to eight subscribers |
| `start_stop` | Create a root actor, start it, request stop and wait for termination |

Each send workload makes a final request per mailbox and verifies the
count. Each subscriber acknowledges its completed batch. The lifecycle
benchmark starts a fresh actor system for each iteration to bound v10's
root registry. System startup and shutdown are outside that timer. The
remaining actor workloads reuse their actors through a timed loop.

## Interpret the result

Criterion records 40 samples per case with a one-second warm-up and a
three-second measurement target. The comparison reports nanoseconds per
completed operation, using the median of each round's sample averages,
then the median across rounds. Negative time changes mean less time for
the same work. The paired range is the minimum and maximum change across
pairs. It describes run-to-run variation. It is not a confidence interval.
For a throughput comparison, divide the baseline time by the candidate
time and subtract one.

`run.json` records the builds, CPU affinity where available and run options.
`summary.csv` contains the comparison. The round directories include
Criterion estimates, samples and logs. To recalculate from saved rounds,
run the following command.

```sh
python3 scripts/criterion/compare.py --summarize benchmark-results/scheduler-study
```

## Check for regressions

Use `--min-improvement 10` to require at least 10% less median time for
every workload in every selected runtime mode. This also fails if v11
takes longer in any individual pair or a workload is missing. A threshold
of `0` checks for regressions only. Both modes write the full CSV before
reporting any time failures.

```sh
python3 scripts/criterion/compare.py --summarize benchmark-results/scheduler-study --min-improvement 10
```

You can also pass the threshold when collecting a fresh comparison.
The script records both executable hashes in `run.json`, rejects identical
binaries and verifies that neither changed during the run. Use a fresh
`CARGO_TARGET_DIR` when comparing worktrees with different source revisions.
It also checks that the operation count per iteration stays
the same across both versions and every round. To verify the comparison
logic without running Cargo, use `python3 -B -m unittest discover -s scripts/criterion`.

A single slow pair deserves investigation. Inspect its raw samples and
repeat the full comparison on a quiet machine before drawing conclusions.
Keep the original run for comparison.

A difference in a managed workload can come from the scheduler, channel,
timers, supervision or the actor framework itself. Compare the raw cases
and the current-thread result before attributing it to a specific cause.
Use a separate trace for individual request percentiles.

## Check memory separately

Run the [heap census](../heap-census/README.md) to measure allocation calls,
peak heap and live bytes for the same framework. It uses its own allocator
and runs each case in a fresh process. Keep it separate from timed runs.
Compare `roots`, `roots_stopped` and `roots_survivor` at the same scale to
see how much storage the runtime keeps after a burst of actors retires.
