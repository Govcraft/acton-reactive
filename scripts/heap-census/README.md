# Measure actor heap use

This standalone program installs DHAT as its own allocator. The framework,
production binaries and [Criterion benchmarks](../criterion/README.md) keep
their normal allocator. Run the census separately from timing experiments.

From the repository root, run

```sh
python3 scripts/heap-census/census.py ../acton-reactive-benchmarks/heap-before --shutdown
```

Use a fresh output directory for each run, outside `target`, because
`cargo clean` deletes everything there. The script builds a release
executable with line numbers, runs each workload in a fresh process and
writes `summary.csv`, a binary hash, DHAT profiles and logs. To check how the
live heap grows with the number of actors, multiply the population.

```sh
python3 scripts/heap-census/census.py ../acton-reactive-benchmarks/heap-larger --scale 4 --cases roots shared supervised watched
```

To profile just one workload with an exact count, run

```sh
CARGO_PROFILE_RELEASE_STRIP=false cargo run --release --locked --manifest-path scripts/heap-census/Cargo.toml -- ask 1000 asks.json
```

## What is counted

Every case uses a current-thread runtime with default features. The program
starts the broker and completes a warm-up request and shutdown of one actor
before tracing. Each profile covers just the measurement interval. Open the
JSON file in a DHAT viewer to trace the allocations to their call sites.

| Case | Unit and end of measurement |
| --- | --- |
| `systems` | One newly launched application with its broker running on the shared scheduler |
| `subscribed` | One application with a subscribed counter after one verified broadcast |
| `roots` | One live counter with two individually registered handlers |
| `roots_stopped` | One counter in the same population after stopping all counters and dropping their handles |
| `roots_survivor` | One counter in the original population after stopping all but the last. Read total live bytes to see how much storage one survivor keeps. |
| `wide` | One live counter with 16 handlers, verified through an early and the final registration |
| `hooked` | The same 16 handlers and four lifecycle hooks |
| `shared` | One live counter sharing the same two handlers through a `Behavior` |
| `supervised` | One live child following the shared behavior, with its observer dropped |
| `watched` | The same child with a retained `SupervisedChild` observer |
| `families` | One live parent and its single adopted child, including the parent's registry |
| `find_small`, `find_wide` | One verified lookup among one or 64 adopted children |
| `lifecycle` | One actor created, started and stopped in a shared system |
| `clone` | One handle cloned and dropped |
| `send` | One increment processed by a synchronous mutable handler |
| `send_warm` | The same eight-byte increment after one full batch drained |
| `send_only` | A warmed increment checked with an atomic count, with no reply in the measurement |
| `send_16`, `send_128` | A fixed 16- or 128-byte array in a warmed inbox |
| `read_sync`, `read_ready` | One read updating an atomic sum with a synchronous handler or `Reply::ready()` |
| `read_async`, `read_warm` | The same read in a future, before and after a full batch has drained |
| `read_yield`, `read_delayed` | The same read in a future yielding once or three times before the update |
| `ask`, `relay` | One verified reply, direct or through a second actor |
| `ask_bytes` | A request and reply, each with its own 4 KiB byte vector |
| `broadcast` | One verified subscriber delivery, eight per publication |
| `broadcast_warm` | The same explicit `BrokerRequest` delivery after one full publication batch drained |
| `publish` | The same warmed delivery using `Broadcaster::broadcast` |
| `subscriptions` | One subscription and removal on a warmed broker, including one flush per batch |
| `spawn` | One spawned and joined task |
| `tasks` | One task in a burst, measured before the first poll |
| `tasks_joined` | One task in the same burst, measured after checking every result |
| `tokens_flat`, `tokens_deep` | One live cancellation token under a common root or in a chain |
| `channel` | One integer delivered through a 64-slot mailbox |

Population cases check every actor with a request and measure before dropping
the handles. The caller's vectors and the supervisor itself are created before
tracing. The supervisor's growing child registry is included. Traffic cases
reuse the actors. The send and read batches include one verification request
except for `send_only`. Compare it with `send_warm` to isolate that request.
Broadcasts include a flush and a check of each subscriber's total.
The warmed cases prime the queue with the same number of messages before
profiling. Their live-byte counts exclude any capacity already allocated
during that batch. Use `send` or `broadcast` to see the cost of queue growth.

## Read the CSV

- Divide `live_bytes` by `units` for the average retained heap per live actor.
  This includes growth in shared registries. Their capacity changes in steps.
- Divide `total_blocks` and `total_bytes` by `units` for allocation calls and
  requested bytes per operation. DHAT counts reallocations, including the full
  requested size on growth. Queue growth and acknowledgements are amortized.
- `peak_bytes` and `peak_blocks` describe the same instant, when live bytes
  peaked. All byte figures concern allocations traced by the Rust allocator.
  They exclude stack space, allocator overhead and memory allocated before
  profiling began.
- `--shutdown` runs each case a second time, tracing through application and
  scheduler teardown. `after_bytes` and `after_blocks` are totals for that
  second process. A live allocation at this point can be a process-wide cache.
  Check its stack and how it scales with the workload before calling it a leak.

Use the same counts, build options and machine on both sides of a comparison.
The wrapper sets empty XDG configuration directories and disables logging.
`--binary` accepts an already built executable for a repeat run.
