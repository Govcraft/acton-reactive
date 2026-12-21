# acton-embassy

Run an Acton handler against an existing Embassy channel. [`EmbassyInbox`]
borrows the channel through its receiver and uses the caller's mutex and
fixed capacity. The library uses `no_std`, requires no allocator, and leaves
the choice of executor and platform to the application.

Embassy channels stay open when senders disappear. Let the handler stop
explicitly with `ControlFlow::Break`. Messages after the stop remain in
the shared channel. Drain or clear them before reusing it for another actor.

```rust
use acton_embassy::EmbassyInbox;
use acton_executor::{run_mailbox, TurnBudget};
use core::ops::ControlFlow;
use embassy_sync::{blocking_mutex::raw::NoopRawMutex, channel::Channel};

# embassy_futures::block_on(async {
// A local channel for a single-threaded task.
let channel = Channel::<NoopRawMutex, u32, 3>::new();
channel.try_send(2).unwrap();
channel.try_send(3).unwrap();
channel.try_send(0).unwrap();
let mut sum = 0;
let result = run_mailbox(
    EmbassyInbox::new(channel.receiver()),
    TurnBudget::default(),
    async move |value| {
        if value == 0 {
            return ControlFlow::Break(sum);
        }
        sum += value;
        ControlFlow::Continue(())
    },
).await;
assert_eq!(result, Some(5));
# });
```

## Run on a desktop

The counter example uses a four-message channel and two Embassy tasks.
A producer sends ten additions and a stop message. The counter yields
after two ready turns and reports 55. A full channel applies backpressure.
An exhausted task pool prevents a new task from starting even if the
channel has space.

The temperature example uses the portable Acton actor API directly.
A sensor forwards six readings and a report request to a threshold actor.
Both actors drain before the example exits.

```sh
cargo run --locked -p acton-embassy --example embassy
cargo run --locked -p acton-embassy --example temperature_embassy
```

## Run on an emulated Cortex-M4

From the workspace root, install `qemu-system-arm` and use the MPS2-AN386
memory map. Both examples use semihosting for output and exit.

```sh
rustup target add thumbv7em-none-eabi
RUSTFLAGS="-L $PWD/acton-executor/examples/mps2-an386 -C link-arg=-Tlink.x" \
  cargo build --locked --release -p acton-embassy --examples --target thumbv7em-none-eabi
for example in embassy temperature_embassy; do
  qemu-system-arm -M mps2-an386 -nographic -semihosting-config enable=on,target=native \
    -kernel target/thumbv7em-none-eabi/release/examples/"$example"
done
```

On hardware, provide the board's startup, critical section and output
facilities.
