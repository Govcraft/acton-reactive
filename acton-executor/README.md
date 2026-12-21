# acton-executor

Acton schedules independent futures and runs cooperative actor loops.
The default build uses `no_std` without an allocator. Use the standalone
scheduler directly or run an actor on an existing runtime. The application
provides device I/O and clocks.

## Run standalone

Reserve static storage for wake signals. Pin each task locally and register
it with the runner. The futures can borrow data and return different types.

```rust
use acton_executor::{Scheduler, Task};
use core::pin::pin;

static SCHEDULER: Scheduler<2> = Scheduler::new();
let samples = [21, 33, 31, 28, 34, 24];
let mut peak = pin!(Task::new(async { samples.iter().max().copied() }));
let mut count = pin!(Task::new(async { samples.len() }));
{
    let mut runner = SCHEDULER.try_start().unwrap();
    runner.spawn(peak.as_mut()).unwrap();
    runner.spawn(count.as_mut()).unwrap();
    runner.run().unwrap();
}
assert_eq!(peak.as_mut().take_output(), Some(Some(34)));
assert_eq!(count.as_mut().take_output(), Some(6));
```

Each `tick()` checks up to `N` slots, polls at most one ready task and
rotates past it. A wake during that poll schedules another turn.
Repeated wakes coalesce.
`run_until_idle()` returns `Poll::Pending` if tasks remain suspended and
`Poll::Ready(())` after the last task exits. Call it again when an event
arrives. Use `tick()` when some tasks are always runnable.

`run()` returns `Err(Idle)` if it needs an external event. For automatic
sleep, use `Scheduler::with_parker` and implement `Parker` with a latched
notification. An event arriving just before sleep must wake the runner.
On targets without native atomic operations provide the platform's
`critical-section` implementation.

Dropping the runner or calling `cancel_all()` drops unfinished futures.
Wakers contain only a reference to static wake storage. A late wake can
cause a spurious poll of a new task in that slot, but cannot access the old
future or deliver a message.
For graceful shutdown, close actor mailboxes and keep running until all
cleanup hooks finish. The [standalone example](../acton-core/examples/temperature/standalone.rs)
runs a client and two actors twice with the same storage.

## Hosted actors

If you already use `acton-reactive`, your managed actors use this loop
automatically. Set a per-actor limit with `ActorConfig::with_turn_budget`.
The full framework still requires Tokio and `std`.

## Pick a mailbox

| Cargo feature | Input to `run_mailbox` | When reception ends |
| --- | --- | --- |
| None | Any implementation of `Inbox` | `poll_next` returns `Ready(None)` |
| `tokio` | Bounded `tokio::sync::mpsc::Receiver<T>` | Senders disconnect and the backlog is empty |
| `embassy-sync` | `embassy_sync::channel::Receiver<'_, M, T, N>` | The channel stays open. Send an explicit stop message. |

`run_mailbox` passes one typed message at a time to an async handler.
`Continue(())` receives more mail. `Break(value)` stops immediately and
returns `Some(value)`. A disconnect returns `None`. On a shared Embassy
channel, later messages stay queued. Drain or clear stale messages before
reusing a channel for a different actor.

### Tokio

```rust
use acton_executor::{run_mailbox, TurnBudget};
use core::ops::ControlFlow;
use tokio::sync::mpsc;

#[tokio::main]
async fn main() {
    let (tx, inbox) = mpsc::channel::<u32>(4);
    let mut sum = 0;
    let actor = tokio::spawn(run_mailbox(
        inbox,
        TurnBudget::default(),
        async move |value| {
            if value == 0 {
                return ControlFlow::Break(sum);
            }
            sum += value;
            ControlFlow::Continue(())
        },
    ));
    for value in [2, 3, 0] {
        tx.send(value).await.unwrap();
    }
    assert_eq!(actor.await.unwrap(), Some(5));
}
```

Use `async move` to put state inside a spawned handler. The portable API
allows borrowing and thread-local state. Tokio checks `Send + 'static` when
you call `spawn`.

### Embassy

The [counter example](examples/embassy.rs) uses Acton's macros, a static
four-message mailbox, and two Embassy tasks. A producer sends ten additions
and a stop message. The counter yields every two ready turns and reports 55.
The example's semihosting output and exit are specific to the emulator.
On hardware, use the board's startup, critical section and output facilities.

Run these commands from the workspace root. For a host run, use

```sh
cargo run --locked -p acton-executor --features embassy-sync --example embassy
```

For a bare-metal Cortex-M4 run, install `qemu-system-arm` and use

```sh
rustup target add thumbv7em-none-eabi
RUSTFLAGS="-L $PWD/acton-executor/examples/mps2-an386 -C link-arg=-Tlink.x" \
  cargo build --locked -p acton-executor --features embassy-sync \
  --target thumbv7em-none-eabi --example embassy
qemu-system-arm -M mps2-an386 -nographic -semihosting-config enable=on,target=native \
  -kernel target/thumbv7em-none-eabi/debug/examples/embassy
```

The `embassy-sync` feature only enables the receiver adapter. The application
chooses its task executor, platform, channel capacity and task pool size.
A full channel applies backpressure. An exhausted task pool prevents a new
instance from starting, even if a mailbox has space.

## Scheduling and shutdown

The default `TurnBudget` permits 64 consecutive ready turns. A turn that
returns `Pending` naturally restores the budget. At the limit, Acton yields
once using the host's scheduling mechanism. The host selects the next task.
A busy handler must still cooperate. This limit cannot preempt it or guarantee
a deadline.

For cancellation, batching, or graceful shutdown, implement `Driver` and call
`run`. The driver receives and processes one event at a time. Return
`Turn::Flush` to finish deferred work, or `Turn::Drain(reason)` to flush and
close admission. After a drain, `Turn::Closed` finishes pending work and
returns the recorded reason. `Turn::Stop(reason)` overrides a drain and
flushes without receiving the backlog. Dropping the actor future skips
asynchronous cleanup.

## Verification

Run `make check-scheduler` from the workspace root for the
[standalone release checks](ARCHITECTURE.md). To check the adapters and
cross-compile the library, use the following commands.

```sh
cargo nextest run --locked -p acton-executor --all-features
cargo check --locked -p acton-executor --lib --no-default-features --target wasm32v1-none
cargo check --locked -p acton-executor --lib --features embassy-sync --target riscv32imac-unknown-none-elf
```
