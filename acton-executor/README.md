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

## Run owned tasks with `std`

Enable the `std` feature for owned tasks, deadlines, channels, task
tracking and cancellation. Choose a current-thread runtime to drive tasks
inside `block_on`, or use `Builder::new_multi_thread()` for a worker pool
that also progresses between calls.

```rust
use acton_executor::runtime::{self, Builder};

let runtime = Builder::new_current_thread().build().unwrap();
let output = runtime.block_on(async {
    let worker = runtime::spawn(async { 6 * 7 });
    worker.await.unwrap()
});
assert_eq!(output, 42);
```

Dropping a task's join handle detaches it. Use `abort` to cancel the
task, or let it finish and await the handle. Dropping the runtime stops
its workers and cancels unfinished work. Complete graceful shutdown first.

On hosts with more than one available CPU, repeated joins and single-slot
replies can avoid a trip through the operating system scheduler. A driver
and at most one idle worker per pool briefly check for a handoff before
sleeping. The first wait after a pause parks immediately. A current-thread
runtime always services its own queue without this extra wait.

## Run without threads

A WebAssembly module built for `wasm32-wasip1` cannot start a thread, so
the hosted runtime has no worker pool and no timer thread there. The
thread that calls `block_on` polls every task and sleeps until the next
deadline.

| Call | Without threads |
| --- | --- |
| `Builder::new_multi_thread`, `worker_threads`, `Runtime::new` | Return a runtime with no pool |
| `runtime::spawn` outside `block_on` | Queues the task until the next `block_on` |
| `task::spawn_blocking` | Runs the operation on the driving thread |
| `block_on` with no ready task and no armed timer | Panics, because nothing could wake it |

The same source therefore builds for a native host and for WASI. Run
`make check-wasi` to execute the single-thread tests in wasmtime. The
threaded WASI targets are untested.

## Let a host event loop drive the runtime

Some hosts own the thread and must never be blocked, such as a browser
page or a GUI toolkit. Call `turn` from the host's loop instead of
`block_on`. A turn runs the tasks that are ready and returns at once.

```rust
use acton_executor::runtime::Builder;
use std::time::Duration;

let runtime = Builder::new_current_thread().build().unwrap();
// The host calls this from any thread that wakes a task between turns.
runtime.on_wake(|| println!("schedule a turn"));
let task = runtime.spawn(async { 6 * 7 });

match runtime.turn() {
    Some(Duration::ZERO) => { /* more is ready: call again soon */ }
    Some(_delay) => { /* a timer needs a turn after this delay */ }
    None => { /* idle until the on_wake callback runs */ }
}
assert!(task.is_finished());
```

`runtime::turn` and `runtime::on_wake` do the same for the process-wide
runtime. A delay is only returned on a target without threads, where a
turn also fires due timers. Elsewhere the timer thread wakes the task and
the callback reports it. The [`acton-web`](../acton-web/README.md) crate
connects these calls to the JavaScript event loop.

On `wasm32-unknown-unknown` the standard library has no clock. Enable the
`web` feature to read JavaScript's `performance.now()` there. The feature
changes nothing on other targets.

## Pick a mailbox

`run_mailbox` passes one typed message at a time to an async handler.
Return `ControlFlow::Continue(())` to receive more mail or
`ControlFlow::Break(value)` to stop immediately with `Some(value)`.
A disconnect returns `None`.

Acton 11 moves the former `tokio` and `embassy-sync` features into separate
crates. Wrap an existing receiver when passing it to `run_mailbox`.

| Source | Input to `run_mailbox` | When reception ends |
| --- | --- | --- |
| Custom transport | Any implementation of `Inbox` | `poll_next` returns `Ready(None)` |
| [Tokio bounded MPSC](../acton-tokio/README.md) | `acton_tokio::TokioInbox::new(receiver)` | The closed channel drains its backlog |
| [Embassy channel](../acton-embassy/README.md) | `acton_embassy::EmbassyInbox::new(channel.receiver())` | Send an explicit stop message |

For Tokio-backed I/O, install `acton_tokio::TokioContext` with
`Builder::thread_context`. Acton polls the tasks while the application's
Tokio runtime drives its I/O and timer services.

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
cargo test --locked -p acton-executor --features std --target wasm32-wasip1 --test single_thread
cargo nextest run --locked -p acton-tokio -p acton-embassy
cargo check --locked -p acton-embassy --lib --no-default-features --target riscv32imac-unknown-none-elf
```
