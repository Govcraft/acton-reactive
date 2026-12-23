# acton-core

Write a typed actor once and run it on a microcontroller or a desktop.
The default build uses `no_std` and requires no allocator. Run actor futures
on Acton's standalone scheduler or an existing async runtime. The platform
provides I/O. On bare metal the platform must also supply
a `critical-section` implementation appropriate for the device.

This is the portable API in the Acton 12 workspace. It has a different API
from the historical `acton-core` 5.x crate.

## Run an actor

A mailbox holds a fixed number of messages. Open it to get a cloneable
producer and a single inbox. The inbox borrows the model for the duration
of the run, so you can inspect its state after shutdown.

```rust
use acton_core::prelude::*;
use core::future::{ready, Future};

#[acton_actor]
struct Counter(u32);

impl Actor for Counter {
    type Message = u32;

    fn handle(&mut self, delta: u32) -> impl Future<Output = Control> {
        self.0 += delta;
        ready(Control::Continue)
    }
}

async fn count() {
    let mailbox = Mailbox::<u32, 2>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    handle.try_send(2).unwrap();
    handle.try_send(3).unwrap();
    handle.close();

    let mut counter = Counter::default();
    assert_eq!(inbox.run(&mut counter).await, Exit::Drained);
    assert_eq!(counter.0, 5);
}
```

Call `count().await` inside a task, or run it directly from synchronous code
using `acton_core::executor::{Scheduler, Task}`. For ongoing traffic, schedule
the inbox and producers concurrently. The [standalone temperature example](examples/temperature/standalone.rs)
registers two actors and a client as three independent tasks.

- **Storage.** Put a mailbox on the stack or declare it as a `static`.
  Capacity must be positive. A second `open()` returns `OpenError::Busy`
  until the previous inbox is released. Old handles stay closed after reuse.
- **Backpressure.** `try_send` returns the original message on `Full` or
  `Closed`. `send(message).await` waits for space and returns the message
  if admission closes first. Accepted messages are processed in FIFO order.
- **Scheduling.** An actor handles one message at a time. Use an
  `async fn handle` to await I/O while borrowing the model. The default
  budget yields after 64 ready turns. Set `inbox.with_turn_budget(budget)`
  to change the budget independently of mailbox capacity.
- **Shutdown.** `on_start` runs once. Calling `close()`, dropping the last
  handle or returning `Control::Drain` closes admission. The actor calls
  `before_stop`, drains accepted work, then calls `after_stop(Exit::Drained)`.
  Returning `Control::Stop` discards the backlog and ends with `Exit::Stopped`.
  A separate task can call `handle.stop().await` to close and wait for
  cleanup. An actor waiting for its own shutdown would deadlock. Dropping
  the running future releases the inbox and queued requests without
  completing asynchronous cleanup hooks.

## Ask for a typed response

Implement `Request` with an associated `Response` type. For a single
request type, use `Call<'static, Read>` as the message and provide a
static reply slot. For multiple commands, add a variant to an enum and
implement `From<Call<'static, Read>>` for it. The actor can forward the
call or answer it once with `call.responder.reply(value)`.

```rust
use acton_core::prelude::*;

#[acton_message]
struct Read;

impl Request for Read {
    type Response = u32;
}

async fn read(handle: &ActorHandle<'_, Call<'static, Read>, 2>) -> Result<u32, AskError> {
    static SLOT: ReplySlot<u32> = ReplySlot::new();
    handle.ask_in(Read, &SLOT).await
}
```

Each outstanding request needs its own slot. Reusing a busy slot returns
`AskError::Busy`. A closed mailbox returns `Closed` before admission.
Dropping an accepted request's responder returns `NoReply`. To impose a
deadline, wrap the entire ask in the host's timeout. Cancellation frees
the slot immediately. Work already accepted can still run, and a late
reply returns its value to the responder without affecting a new caller.

The optional `#[acton_actor]` and `#[acton_message]` macros add the usual
Acton derives and thread-safety checks. Keep a move-only responder in a
plain enum. Implement `Actor` directly for scoped or thread-local models.

## Choose a host

| Feature | Effect |
| --- | --- |
| Default | Use caller-provided storage and run on Acton or another executor. |
| `alloc` | `channel::<M, N>()` creates owned endpoints. `handle.ask(request)` allocates a fresh reply slot. |

An `inbox.run(&mut model)` future yields cooperatively on any executor.
Acton 11 removes the `tokio` feature. If you already have a Tokio or
Embassy task host, run the future there directly. For existing host
channels, see [acton-tokio](../acton-tokio/README.md) and
[acton-embassy](../acton-embassy/README.md).

In a managed application, enable the `portable` feature on
`acton-reactive`. It exposes this API under `acton_reactive::portable`
with `alloc` enabled. See the
[managed actor integration test](../acton-reactive/tests/portable_tests.rs).

## Call an actor on the board or a host

Define a `Request` with a stable `routing::Rpc::NAME` and bounded
`routing::Payload` codecs. Use `routing::ActorRef::local` for a mailbox
and `bind_remote` for an authorized host operation. The calling code keeps
using `ask`. Provide a `routing::Client` with an authenticated `Exchange`.
The optional `secure-link` feature adds `link::datagram::Channel`.

Use `storage::Journal` to checkpoint a controller and `routing::DurableRef`
to queue commands. Both accept a `storage::Flash` driver with two
independently erasable banks. `RamFlash` is a volatile test driver.
An outbox needs a host that records each result by scope and sequence.
Only acknowledge a saved reply after consuming it durably. See the
[device guides](https://govcraft.github.io/acton-reactive/docs/distributed/device-links).

## Resolve an exported address

Run `cargo run --locked -p acton-core --no-default-features --example addressed`.
The [example](examples/addressed/main.rs) maps a public `agent://` identity
to a local ERN and a live mailbox. It rejects a different trust root,
capability path or ID, and requires a new binding after the mailbox reopens.
Only the example depends on `agent-uri` and `acton-ern`. The AVR variant
accepts compact routes assigned by a gateway. See the
[architecture guide](../acton-executor/ARCHITECTURE.md) for the limits
of this example and the device measurements.

## Run the same temperature check on each host

Run these commands from the workspace root. A sensor actor forwards six
simulated readings to a threshold actor. The test fills a mailbox, retries
the rejected reading, requests a report and waits for both actors to drain.
An alarm counts each transition from below 30 °C to at least 30 °C.
A successful run reports `6 samples, 2 alarms, peak 34 C`.

### Desktop

The [standalone entry point](examples/standalone/main.rs) runs the workload
twice to verify that both mailboxes, the reply slot and the scheduler can
be reused. The [Embassy](../acton-embassy/examples/temperature_embassy/main.rs)
and [Tokio](../acton-tokio/examples/temperature_tokio/main.rs) entry points
run the same application futures on an existing runtime.

```sh
cargo run --locked -p acton-core --no-default-features --example standalone
cargo run --locked -p acton-embassy --example temperature_embassy
cargo run --locked -p acton-tokio --example temperature_tokio
```

### Cortex-M4 in QEMU

Install `qemu-system-arm` and use the MPS2-AN386 memory map from
`acton-executor`. This build uses semihosting for output and exit.

```sh
rustup target add thumbv7em-none-eabi
RUSTFLAGS="-L $PWD/acton-executor/examples/mps2-an386 -C link-arg=-Tlink.x" \
  cargo build --locked --release -p acton-core --example standalone --target thumbv7em-none-eabi
qemu-system-arm -M mps2-an386 -nographic -semihosting-config enable=on,target=native \
  -kernel target/thumbv7em-none-eabi/release/examples/standalone
```

### ATmega328P at 16 MHz

The [AVR entry point](examples/temperature/avr.rs) uses Acton's scheduler
for both runs and reports the result over USART0 TX at
9600 baud, 8N1. It reads no physical sensor. Install `avr-gcc`,
`avr-libc` and `simavr` for a local simulation.

```sh
rustup toolchain install nightly-2026-08-21 --profile minimal --component rust-src
CARGO_PROFILE_RELEASE_OPT_LEVEL=s CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_STRIP=none \
  CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 RUSTFLAGS="-C target-cpu=atmega328p -C panic=abort" \
  cargo +nightly-2026-08-21 build -Zbuild-std=core --locked --release --target avr-none \
  -p acton-core --no-default-features --example standalone
simavr -m atmega328p -f 16000000 target/avr-none/release/examples/standalone.elf
```

The firmware idles after reporting. Press Ctrl+C to exit the simulator.
These commands leave any attached board untouched.
