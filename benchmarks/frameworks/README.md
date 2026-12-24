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

Medians of 8 rounds on a 4-vCPU Xeon at 2.30 GHz virtual machine, Linux 6.18,
Rust 1.97, default release profile. Nanoseconds for each operation unless
noted. Lower is better and the best is bold. Bold does not mean significant:
`compare.py` prints a 95% interval for each ratio.

### One thread

| | Acton | Actix | Ractor | Kameo |
|---|--:|--:|--:|--:|
| `ask` | 612 | **335** | 513 | 574 |
| `tell` | 82.4 | **48.8** | 206 | 275 |
| `tell_large`, 256 bytes | 165 | **69.7** | 251 | 324 |
| `burst`, 1M messages | 82.6 | **68.9** | 218 | 268 |
| `ring`, one hop | 117 | **46.7** | 170 | 275 |
| `lifecycle` | 3,570 | **1,048** | 2,724 | 4,842 |

### Four actor threads

| | Acton | Actix | Ractor | Kameo |
|---|--:|--:|--:|--:|
| `ask`, back to back | **1,580** | 25,250 | 32,861 | 32,809 |
| `tell` | **188** | 607 | 490 | 661 |
| `burst`, 1M messages | **244** | 511 | 360 | 771 |
| `fan_in`, 4 producers | **221** | 277 | 308 | 562 |
| `pairs`, Actix colocated | 25.9 | **20.6** | 96.5 | 118 |
| `pairs_cross`, Actix split | **25.8** | 95.3 | 97.0 | 118 |
| `ring`, one hop | **68.7** | 207 | 258 | 293 |
| `cpu_even` | **1,998** | 2,068 | 2,060 | 2,052 |
| `cpu_skewed` | 3,742 | 3,182 | **2,868** | 2,886 |
| `lifecycle` | 6,086 | 25,311 | 4,559 | **4,206** |

### Latency and memory

| | Acton | Actix | Ractor | Kameo |
|---|--:|--:|--:|--:|
| `latency_idle` p50, us | 51.5 | **49.0** | 59.9 | 58.4 |
| `latency_busy` p50, us | **1.6** | 1,317 | 23.3 | 16.1 |
| `latency_busy` p99, us | **6.7** | 59,393 | 51.7 | 48.9 |
| Bytes for an idle actor | 2,534 | **824** | 7,752 | 7,002 |
| Peak MiB, `burst/0` | 4.8 | 80.7 | 89.9 | **4.8** |


## Reading them

- **The back-to-back `ask` gap is about wake-ups.** An idle Acton thread spins
  briefly before it parks. The others pay for a futex wake in each direction.
  With a 200 us pause before each request every thread has parked, and the
  medians are 49 to 60 us (`latency_idle`).
- **`latency_busy` probes light actors while two others compute without end.**
  An Actix actor stays on its arbiter. Tokio's `LocalSet` looks at wakes from
  other threads every 31 polls, and one poll can handle 256 messages of 8 us,
  which gives about 60 ms. Actix guidance is to move such work to
  `SyncArbiter`. The other three run a light actor on any free worker.
- **`cpu_skewed` is a batch, and Acton is last.** Its workers share one FIFO
  queue, so the hottest actor's serial work is left until the end. Its producer
  also blocks on the full inbox. An inbox of 200,000 messages brought Acton from
  about 3,700 to 2,770 ns. Actix ranges from 2,670 to 3,110 ns, depending on
  which arbiters the hot actors land on (`PLAN_SEED`).
- **Ractor messages share one enum.** A large inline variant makes every message
  that large, so the benchmark boxes it. Leaving it inline doubled the time of
  `pairs`.
- **Message rate only matters with small handlers.** With 8 us of work in each
  message the four are within about 4% (`cpu_even`).
- **Build options do not change the order.** Without their tracing features
  Ractor takes 6 to 27% less time and Kameo up to 5% less. With fat LTO and
  `catch-handler-panics` off, Acton gained 10 to 15% on one thread, and Actix
  still led.

## Batched mailbox receives

Acton takes a whole mailbox backlog under one lock. Before and after that
change, medians of 7 alternating rounds:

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

The receiver's progress needs its own cache line. Without it, `tell` across
threads was 7% slower than before the change.

## Where Acton spends the time

From `perf record -e cpu-clock`, before the change above. The virtual machine
has no hardware counters.

- `tell/0`: about 28% in locking and unlocking the mailbox mutex, about 11% in
  `Arc` reference counts, about 5% in the handler lookup by `TypeId`.
- `tell_large/0`: about 15% in `memmove` and about 20% in the allocator.
- `lifecycle/0`: roughly 16% in generating the actor's `Ern`, which includes a
  UUIDv7 and a `getrandom` call, and over 20% in the allocator.

## Limits

One virtual machine with four CPUs, where wake-ups cost more than on bare
metal. Larger core counts, NUMA, remoting, supervision and publish-subscribe
are untested.
