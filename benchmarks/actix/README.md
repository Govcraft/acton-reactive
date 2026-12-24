# Acton Reactive and Actix, side by side

A standalone workspace that runs the same workloads on this checkout of
`acton-reactive` and on `actix` 0.13.6. It is not a member of the main
workspace, so Actix and Tokio stay out of its lockfile.

```sh
cd benchmarks/actix
cargo build --release
python3 compare.py target/release/actix-comparison results.json   # about 3 minutes
```

`--only ask/0,tell/4` selects workloads. Leave the machine idle meanwhile.
`src/common.rs` describes each workload.

## Method

- Every sample is a new process. Rounds alternate which framework goes first.
- `/0` runs everything on one thread. `/4` uses four actor threads and a
  separate driver thread.
- Both mailboxes hold 512 messages, Acton's default. Windowed workloads keep
  at most 256 messages in flight for each producer.
- Actix actors go round-robin on arbiters and receive messages by `do_send`.
  That call ignores the mailbox bound. Acton's `send` waits when it is full.

## Results

Medians of 8 rounds on a 4-vCPU Xeon at 2.30 GHz virtual machine, Linux 6.18,
Rust 1.97, default release profile, version 12.0.0. Nanoseconds for each
operation, lower is better. A ratio above 1 means Acton is faster. The
interval is a 95% bootstrap interval for the ratio.

| Workload | Acton | Actix | Actix / Acton | Interval |
|---|--:|--:|--:|--:|
| **One thread** | | | | |
| `ask` | 631 | 346 | 0.55 | 0.54-0.56 |
| `tell` | 91.7 | 46.7 | 0.51 | 0.49-0.52 |
| `tell_large`, 256 bytes | 175 | 65.1 | 0.37 | 0.36-0.39 |
| `burst`, 1M messages | 90.6 | 71.7 | 0.79 | 0.78-0.82 |
| `ring`, one hop | 124 | 44.3 | 0.36 | 0.35-0.36 |
| `lifecycle` | 3,501 | 1,045 | 0.30 | 0.29-0.30 |
| **Four actor threads** | | | | |
| `ask`, back to back | 1,723 | 26,664 | 15.5 | 14.7-16.0 |
| `latency_idle` p50 | 51,838 | 52,907 | 1.02 | 1.00-1.50 |
| `tell` | 223 | 596 | 2.67 | 2.63-2.75 |
| `burst`, 1M messages | 361 | 523 | 1.45 | 1.35-1.49 |
| `fan_in`, 4 producers | 249 | 257 | 1.04 | 1.01-1.07 |
| `pairs`, Actix colocated | 28.0 | 19.9 | 0.71 | 0.69-0.89 |
| `pairs_cross`, Actix split | 28.1 | 96.9 | 3.45 | 3.39-3.55 |
| `ring`, one hop | 77.9 | 218 | 2.80 | 2.69-2.88 |
| `cpu_even` | 2,000 | 2,090 | 1.05 | 1.00-1.12 |
| `cpu_skewed` | 3,711 | 3,195 | 0.86 | 0.86-0.87 |
| `lifecycle` | 6,001 | 24,698 | 4.12 | 3.93-4.23 |

| Other measurements | Acton | Actix |
|---|--:|--:|
| Resident bytes for an idle actor | 2,358 | 824 |
| Peak memory, `burst/0` | 4 MiB | 80 MiB |
| Allocations for each small `tell` | 0 | 2 |
| `latency_busy` p50 | 1.6 us | 254 us |
| `latency_busy` p99 | 17 us | 63 ms |

With fat LTO, one codegen unit and `catch-handler-panics` off, Acton gains
10 to 15% on most single-thread workloads. Actix still leads all of them.

## Reading them

- **The `ask/4` gap is about wake-ups.** An idle Acton thread spins briefly
  before it parks. An arbiter parks at once and pays for a futex wake in each
  direction. With a 200 us pause before each request both have parked, and the
  difference disappears (`latency_idle`).
- **`latency_busy` is a saturated arbiter.** Two actors compute without end
  and eight light ones are probed. Acton runs a light actor on any free worker.
  An Actix actor stays on its arbiter. Tokio's `LocalSet` looks at wakes from
  other threads every 31 polls, and one poll can handle 256 messages of 8 us,
  which gives the 63 ms. Actix guidance is to move such work to `SyncArbiter`.
- **`cpu_skewed` is a batch.** Acton's workers share one FIFO queue, so the
  hottest actor gets fair turns and its serial work is left until last. Its
  producer also blocks on the full inbox. An inbox of 200,000 messages brings
  it to about 2,770 ns. Actix ranges from 2,670 to 3,110 ns, depending on which
  arbiters the hot actors land on (`PLAN_SEED`), so that is a draw.
- **Message rate only matters with small handlers.** With 8 us of work in each
  message the two are within about 5% (`cpu_even`).

## Where Acton spends the time

From `perf record -e cpu-clock`. The virtual machine has no hardware counters.

- `tell/0`: about 28% in locking and unlocking the mailbox mutex, about 11% in
  `Arc` reference counts, about 5% in the handler lookup by `TypeId`.
- `tell_large/0`: about 15% in `memmove` and about 20% in the allocator.
- `lifecycle/0`: roughly 16% in generating the actor's `Ern`, which includes a
  UUIDv7 and a `getrandom` call, and over 20% in the allocator.

## Limits

One virtual machine with four CPUs, where wake-ups cost more than on bare
metal. Larger core counts, NUMA, IPC, supervision and the broker are untested.
