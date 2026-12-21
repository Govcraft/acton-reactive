# Portable actors and device links in Acton 11

Choose `acton-core` 11 directly for `no_std` firmware. Its default
bounded mailbox and the `acton-executor` scheduler need no allocator.
`acton_core::executor` re-exports the scheduler. On bare metal provide a
`critical-section` implementation for the target. A managed host can
enable `acton-reactive`'s `portable` feature to access `acton_core` with
`alloc` as `acton_reactive::portable`. The managed host still needs `std`.

## Run a typed mailbox

Use a separate module for the portable prelude. Here is a host executable
depending only on `acton-core`. The actor and its mailbox can run inside
a board's entry point too.

```rust
use acton_core::{
    executor::{Scheduler, Task},
    prelude::*,
};
use core::pin::pin;

#[acton_actor]
struct Counter(u32);

impl Actor for Counter {
    type Message = u32;
    async fn handle(&mut self, amount: u32) -> Control {
        self.0 += amount;
        Control::Continue
    }
}

fn main() {
    static SCHEDULER: Scheduler<1> = Scheduler::new();
    let mailbox = Mailbox::<u32, 2>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    handle.try_send(2).unwrap();
    handle.try_send(3).unwrap();
    handle.close();
    let mut counter = Counter::default();
    {
        let mut task = pin!(Task::new(inbox.run(&mut counter)));
        {
            let mut runner = SCHEDULER.try_start().unwrap();
            runner.spawn(task.as_mut()).unwrap();
            runner.run().unwrap();
        }
        assert_eq!(task.as_mut().take_output(), Some(Exit::Drained));
    }
    assert_eq!(counter.0, 5);
}
```

- Pin each task for the runner's lifetime. Schedule producers alongside
  the actor if they may wait for capacity. `run()` reports idle when
  unfinished tasks need an external wake. Integrate `run_until_idle`
  with the platform wake source for ongoing I/O.
- Opening grants one inbox. `try_send` reports `Full` or `Closed` and
  returns the original message. `send(...).await` waits for capacity.
  `Control::Drain` closes admission and finishes accepted work.
  `Control::Stop` discards the backlog. A stale handle remains closed
  after the mailbox reopens.
- For requests implement the portable `Request` and accept `Call`
  messages. Reserve one `ReplySlot` per outstanding `ask_in`. Reject
  overload explicitly and apply deadlines outside the operation.

## Ask a host actor from firmware

Use `acton-core` 11.1 and enable `distributed,portable` on the host.
Keep the decision about location outside the calling actor.

1. Implement `acton_core::Request` and `routing::Rpc` on the operation.
   Give `Rpc::NAME` a stable, versioned name. Use `routing::Payload`
   for the request and response. Reject unknown tags and extra bytes.
2. Implement `Exchange` over an authenticated transport with a deadline.
   Bind a nonzero session using `Client::<_, 128>::new(link, 1)?`.
   Share the client between references. Only one exchange can run at
   a time. Handle `Busy` or serialize calls through an actor.
3. Bind `ActorRef::<Check, _, 128>::remote(&client, uri)?` to a canonical
   agent URI. For a local binding supply the typed mailbox handle and
   a caller-owned `ReplySlot` to `ActorRef::local`. Use `bind_local`
   and `bind_remote` at safe boundaries. Both use `ask(check).await`.
   Rebinding alone never transfers state or undoes an admitted call.
4. Give each authenticated device a private `DeviceGateway::<128>::new()`.
   Grant an exact URI and operation via `register::<Check, _, _>` or use
   `register_remote::<Check>` with a `RemoteActor` and a deadline. The
   latter requires matching hosted and portable operation names.
   Pass authenticated frames to `exchange` and seal each response.
5. Use `withdraw::<Check>(uri)` to revoke an operation. Cached aliases
   expire. Call `client.reconnect(higher_session)?` to invalidate routes
   on reconnect. Retain secure counters or provision a new key.
   Only a pre-dispatch expiration permits automatic rediscovery and retry.

Budget `MAX` bytes for each direction, up to 65,535. The client fragments
data in 59-byte pieces inside the 64-byte payload. Reserve additional space
for the selector, the transport and the future itself. Use
[device outboxes](transactions.md) to retry mutations across resets.

Run `cargo nextest run --locked -p acton-reactive --features ordered,portable --test device_client_tests --test device_durable_tests`
on a Unix host. Exercise denied operations, changed grants, cancellations
and replies lost after commit.

## Bridge a trusted device stream

Enable `distributed,portable` on the host and use [an authenticated
export](distributed.md). Keep network identities and URI routing on
the host. Provision the device session, alias and generation at both ends.
Host and device must agree on the payload codec. The 14-byte header carries
a nonzero correlation number and route. Payloads are bounded at 64 bytes.

```rust
use acton_core::{
    link::{Binding, Frame, Kind, Route, MAX_FRAME_LEN},
    Mailbox,
};

fn main() {
    let mailbox = Mailbox::<u8, 2>::new();
    let (handle, _inbox) = mailbox.open().unwrap();
    let route = Route::new(7, 1, 1).unwrap();
    let binding = Binding::new(route, handle).unwrap();
    let mut packet = [0; MAX_FRAME_LEN];
    let n = Frame::tell(route, 1, &[21]).unwrap().encode(&mut packet).unwrap();
    let frame = Frame::decode(&packet[..n]).unwrap();
    let receipt = binding.try_send(frame, |bytes| match bytes {
        [reading] => Some(*reading),
        _ => None,
    }).unwrap();
    assert_eq!(receipt.kind(), Kind::Accepted);
    assert_eq!(receipt.correlation(), 1);
}
```

The device checks the route before mailbox admission. `Kind::Accepted`
acknowledges that admission. For a query, correlate a reply with the
original request. The stream itself needs a trusted link. A session or
generation number cannot authenticate a peer.

Use `DeviceLink::new` with a nonzero session and a `futures-io` stream.
Implement `DevicePayload` and, for replies, `DeviceRequest`. On
`Export::gateway` register `device_message` or `device_request` and
allow only the intended peers. There is one outstanding exchange per
link. Handle `Busy` and replace a retired stream with a fresh session.
Increase the generation when reusing an alias and avoid wraparound.

Run `cargo nextest run --locked -p acton-reactive --features distributed,portable --test device_gateway_tests`
from the workspace to exercise the host path.

## Connect a Wi-Fi device

For device-initiated datagrams use `acton-core` with `secure-link`.
Provision a fresh 32-byte key for the pair of `link::datagram::Channel`
instances. Use `Role::Device` and `Role::Gateway`. `open` verifies direction,
authenticity and the packet counter. Retry a logical request with a new
`seal`. Keep counters through a route change. If either counter is lost,
provision a fresh key before reconnecting. Keep credentials out of source,
firmware images, logs and diagnostics.

See `devices/monitor/README.md` in the Acton workspace. The 11.1 sample
calls the same thermostat on the board and through the gateway. The CSV
records where each decision ran. A pure check can safely fall back to the
local mailbox when the host response is lost. The gateway
acknowledges a reading after syncing the CSV. The device queues up to 32
readings in RAM across wireless outages. That queue does not survive
a power loss. A separate authenticated controller observes `APPLIED`
only after the threshold is reflected in a stored reading.

```sh
make check-edge
make emulate-esp32c6
```

The emulator boots the RISC-V ESP32-C6 firmware and uses virtual Wi-Fi.
The classic ESP32 uses Xtensa. Check radio behavior and GPIO wiring on
the intended physical board before drawing hardware conclusions.
