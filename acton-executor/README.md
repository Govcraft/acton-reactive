# acton-executor

An actor loop that runs on a host's async executor. The default build uses
only `core`, with no allocator or runtime dependency. The host provides the
mailbox, wakes sleeping tasks and drives I/O. Acton limits how much ready
work an actor can consume and coordinates shutdown.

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

```sh
cargo nextest run --locked -p acton-executor --all-features
cargo check --locked -p acton-executor --lib --no-default-features --target wasm32v1-none
cargo check --locked -p acton-executor --lib --features embassy-sync --target riscv32imac-unknown-none-elf
```
