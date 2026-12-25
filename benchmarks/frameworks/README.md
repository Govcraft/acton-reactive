# Acton Reactive and other actor frameworks

A standalone workspace that runs the same workloads on this checkout of
`acton-reactive`, `actix` 0.13.6, `ractor` 0.16.6 and `kameo` 0.22.2. It is not
a member of the main workspace, so none of them enter its lockfile.

```sh
cd benchmarks/frameworks
cargo build --release
python3 compare.py target/release/framework-comparison results.json   # about 8 minutes
```

`--only ask/0,tell/4` and `--sides acton,kameo` select a part. Leave the
machine idle meanwhile. `src/common.rs` describes each workload.

## Method

- Every sample is a new process. Rounds rotate which framework goes first.
- One-thread workloads run everything on one thread. The others use four actor
  threads and a separate driver thread.
- Bounded mailboxes hold 512 messages, Acton's default. Windowed workloads
  keep at most 256 messages in flight for each producer.
- Each side uses its usual fire-and-forget send. Acton `send` and Kameo `tell`
  wait when the mailbox is full. Actix `do_send` ignores the bound and
  Ractor's mailbox has none.
- Actix actors go round-robin on arbiters. Ractor and Kameo run on Tokio's
  multi-threaded runtime. All use their default features.

## Results

Medians of 8 rounds on a 4-vCPU Xeon at 2.10 GHz virtual machine, Linux 6.18,
Rust 1.97, default release profile. This machine was noisier than usual, so
read differences under about 10% as a draw. Nanoseconds for each operation unless
noted. Lower is better and the best is bold. Bold does not mean significant:
`compare.py` prints a 95% interval for each ratio.

### One thread

| | Acton | Actix | Ractor | Kameo |
|---|--:|--:|--:|--:|
| `ask` | 974 | **571** | 811 | 1,015 |
| `tell` | 143 | **98.3** | 318 | 470 |
| `tell_large`, 256 bytes | 262 | **122** | 388 | 577 |
| `burst`, 1M messages | 154 | **101** | 337 | 446 |
| `ring`, one hop | 195 | **81.1** | 320 | 486 |
| `lifecycle` | 6,778 | **2,008** | 5,099 | 8,716 |

### Four actor threads

| | Acton | Actix | Ractor | Kameo |
|---|--:|--:|--:|--:|
| `ask`, back to back | **2,468** | 31,718 | 43,672 | 43,602 |
| `tell` | **246** | 831 | 664 | 884 |
| `burst`, 1M messages | **332** | 658 | 495 | 1,036 |
| `fan_in`, 4 producers | 278 | **257** | 460 | 748 |
| `pairs`, Actix colocated | 40.5 | **40.2** | 142 | 169 |
| `pairs_cross`, Actix split | **39.8** | 117 | 140 | 165 |
| `ring`, one hop | **95.2** | 253 | 327 | 484 |
| `cpu_even` | **2,601** | 2,691 | 2,731 | 2,738 |
| `cpu_skewed` | **3,702** | 4,171 | 3,791 | 3,847 |
| `lifecycle` | 9,268 | 13,413 | 6,739 | **6,666** |

### Latency and memory

| | Acton | Actix | Ractor | Kameo |
|---|--:|--:|--:|--:|
| `latency_idle` p50, us | **88.5** | 91.7 | 107 | 111 |
| `latency_busy` p50, us | **2.1** | 1,134 | 26.9 | 21.2 |
| `latency_busy` p99, us | **39.5** | 86,120 | 62.1 | 59.3 |
| Bytes for an idle actor | 2,534 | **826** | 7,752 | 7,001 |
| Peak MiB, `burst/0` | 5.2 | 81.2 | 90.3 | **5.1** |


## Reading them

- **The back-to-back `ask` gap is about wake-ups.** An idle Acton thread spins
  briefly before it parks. The others pay for a futex wake in each direction.
  With a 200 us pause before each request every thread has parked, and the
  medians are 89 to 111 us (`latency_idle`).
- **`latency_busy` probes light actors while two others compute without end.**
  An Actix actor stays on its arbiter. Tokio's `LocalSet` looks at wakes from
  other threads every 31 polls, and one poll can handle 256 messages of 8 us,
  which gives about 60 ms on an idle machine and 86 ms here. Actix guidance is to move such work to
  `SyncArbiter`. The other three run a light actor on any free worker.
- **`cpu_skewed` is a batch with Zipf-distributed load.** Every framework gives
  its actors fair turns, so the hottest actor's serial work is left until the
  end. Acton, Ractor and Kameo finish within 4% of each other. Actix depends on
  which arbiters the hot actors land on (`PLAN_SEED`).
- **Ractor messages share one enum.** A large inline variant makes every message
  that large, so the benchmark boxes it. Leaving it inline doubled the time of
  `pairs`.
- **Message rate only matters with small handlers.** With 8 us of work in each
  message the four are within about 5% (`cpu_even`).
- **Build options do not change the order.** Without their tracing features
  Ractor takes 6 to 27% less time and Kameo up to 5% less. With fat LTO and
  `catch-handler-panics` off, Acton gained 10 to 15% on one thread, and Actix
  still led.

## Changes to Acton measured here

Each table compares Acton before and after one change, over alternating
rounds. The first was measured on a 2.30 GHz machine and the others on this one.

**Batched mailbox receives.** The actor takes a whole mailbox backlog under one
lock. The receiver's progress needs its own cache line. Without it, `tell`
across threads was 7% slower than before the change.

| | Before | After | Speed-up | Interval |
|---|--:|--:|--:|--:|
| `tell`, one thread | 92.1 | 85.8 | 1.07 | 1.06-1.10 |
| `ring`, one thread | 124 | 119 | 1.05 | 1.01-1.07 |
| `tell`, four threads | 216 | 186 | 1.16 | 1.13-1.19 |
| `burst`, four threads | 362 | 251 | 1.44 | 1.39-1.57 |
| `fan_in`, four threads | 255 | 217 | 1.18 | 1.14-1.20 |
| `pairs`, four threads | 27.8 | 25.6 | 1.08 | 1.08-1.09 |
| `ask`, four threads | 1,631 | 1,654 | 0.99 | 0.96-1.02 |
| Bytes for an idle actor | 2,357 | 2,534 | 0.93 | 0.93-0.93 |

**Patient wakes for blocked senders.** Once a hot actor's inbox filled, each
message it handled woke a sleeping worker to run the blocked sender, which
added one message and slept again. That was about 9,200 context switches in
one `cpu_skewed` run. While the reader holds more mail, the sender is now
queued without that wake, and the reading worker takes it when its own poll
ends. The same run then makes about 740.

| | Before | After | Speed-up | Interval |
|---|--:|--:|--:|--:|
| `cpu_skewed` | 4,738 | 3,679 | 1.29 | 1.25-1.33 |
| `fan_in`, four threads | 292 | 285 | 1.02 | 1.00-1.06 |
| `pairs`, four threads | 40.9 | 41.5 | 0.99 | 0.94-1.05 |
| `burst`, four threads | 302 | 306 | 0.99 | 0.90-1.07 |
| `ring`, four threads | 92.0 | 96.3 | 0.96 | 0.89-1.08 |
| `lifecycle`, four threads | 9,101 | 9,069 | 1.00 | 0.95-1.09 |
| `ask`, four threads | 2,586 | 2,646 | 0.98 | 0.83-1.12 |

**Actor identifiers without a system call.** A new top-level actor's name went
through `Ern::with_root`, which tries it as a complete identifier, rewrites it
into a legal prefix and reads random bytes from the system: about 600 ns. A
name that is already a legal prefix now skips the first two, and the bytes come
from a keyed hash that each thread seeds from the system once: about 190 ns.
Other names take the old path. Medians of 30 alternating rounds of 100,000
actors, taken after the tables above, so compare them only with each other.

| | Before | After | Speed-up | Interval |
|---|--:|--:|--:|--:|
| `lifecycle`, one thread | 4,235 | 3,973 | 1.07 | 1.00-1.22 |
| `lifecycle`, four threads | 7,223 | 6,558 | 1.10 | 1.05-1.17 |

In a rerun of `lifecycle` alone for all four, Ractor took 0.90 of Acton's time
on one thread (0.72-1.15) and 0.94 on four (0.85-1.02), and Kameo 1.70 and 0.83
(0.80-0.93).

## Where Acton spends the time

From `perf record -e cpu-clock`, before the changes above. The virtual machine
has no hardware counters.

- `tell/0`: about 28% in locking and unlocking the mailbox mutex, about 11% in
  `Arc` reference counts, about 5% in the handler lookup by `TypeId`.
- `tell_large/0`: about 15% in `memmove` and about 20% in the allocator.
- `lifecycle/0`: roughly 16% in generating the actor's `Ern`, which includes a
  UUIDv7 and a `getrandom` call, and over 20% in the allocator. With the
  cheaper identifier, one `lifecycle` round makes 22 allocations for each
  actor, against 15 for Actix, 19 for Ractor and 20 for Kameo. From
  `valgrind --tool=dhat`: six build the `Ern`, all inside `acton-ern`. Nine
  build the actor: the mailbox, the handler table, the handle, its address,
  its task tracker, the root registration, a cancellation token, the task and
  its join state. Four serve the `ask`, one the wait in `stop`, and two are
  the benchmark's own `join_all`.
- The mailbox is the one allocation with 64-byte alignment, which takes the
  allocator's slow path. Padding the receiver's counter instead made
  `lifecycle` 1.05 to 1.08 times faster and `fan_in` 0.97 (0.96-0.97), so it
  was left as it is.

## Limits

One virtual machine with four CPUs, where wake-ups cost more than on bare
metal. Larger core counts, NUMA, remoting, supervision and publish-subscribe
are untested.
