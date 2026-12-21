---
title: Device links
nextjs:
  metadata:
    title: Device links
    description: Call an authorized host actor from firmware or forward a host request to a device through a bounded gateway.
---

A device can ask a host actor for a decision or serve requests from a host.
The gateway authenticates peers and grants access to individual operations.
Use `acton-core` without `std` on the board. On the host, enable both
`distributed` and `portable`.

```shell
cargo add acton-reactive@11.1 --features distributed,portable
cargo add serde --features derive
```

| Initiator | On the device | On the host |
| --- | --- | --- |
| The device asks for a decision | `routing::ActorRef` and `Client` | `DeviceGateway` |
| The device queues a mutation | `routing::DurableRef` | `DeviceGateway::register_durable` with `ordered` |
| The host calls a device | `link::Binding` | `DeviceLink` on an [authenticated gateway](/docs/distributed/connecting-nodes) |

{% callout type="warning" title="Trust the device transport separately" %}
The compact link provides framing and stale-route checks. It has no peer
authentication or encryption of its own. Use a physically trusted connection
or an independently secured stream. Never forward an untrusted network
socket straight to the device codec.
{% /callout %}

## Choose a transport

Use `DeviceLink` for a trusted byte stream that carries compact requests
from the gateway. For device-initiated UDP exchanges, the `secure-link`
feature of `acton-core` adds `link::datagram::Channel`. The
[ESP32 monitor](/docs/distributed/esp32-monitor) demonstrates a gateway
that sends control decisions in authenticated replies to readings.

```shell
cargo add acton-core@11.1 --no-default-features --features secure-link
```

Create one channel with `Role::Device` and one with `Role::Gateway`
using the same fresh 32-byte session key. `seal` writes an authenticated
packet into caller-provided storage. `open` checks the direction,
authenticity and packet counter before returning a frame. Late or replayed
packets are rejected. Retry a logical request by sealing it again.

Retain channel counters across reconnects, even as the route session
changes. A reboot that loses either counter requires a fresh key. Provision
that key separately through a trusted path and never reuse it for a new
pair of channels. The gateway still owns authorization of the URI.

## Ask a host actor from firmware

Keep the operation definition in a shared `no_std` crate. This example
compares the result of a pure check at two locations. The deployment code
changes the binding between calls. The application always calls `ask`.

```rust
use acton_core::{
    routing::{ActorRef, Client, Error, Exchange, Payload, Rpc},
    ActorHandle, Call, ReplySlot, Request,
};

const URI: &str = "agent://lab.example/greenhouse/check_01h455vb4pex5vsknk084sn02q";

struct Temperature(u8);
impl Request for Temperature {
    type Response = bool;
}
impl Rpc for Temperature {
    const NAME: &'static str = "example.hot.v1";
}
impl Payload for Temperature {
    fn encode(&self, out: &mut [u8]) -> Result<usize, Error> {
        self.0.encode(out)
    }
    fn decode(bytes: &[u8]) -> Result<Self, Error> {
        u8::decode(bytes).map(Self)
    }
}

async fn check<'a, 's, T: Exchange>(
    local: &'a ActorHandle<'a, Call<'s, Temperature>, 1>,
    slot: &'s ReplySlot<bool>,
    client: &'a Client<T, 64>,
) -> Result<(), Error> {
    let mut alarm = ActorRef::local(local, slot);
    let first = alarm.ask(Temperature(30)).await?;
    alarm.bind_remote(client, URI)?;
    let second = alarm.ask(Temperature(30)).await?;
    assert_eq!(first, second);
    Ok(())
}
```

Run the local inbox on the device scheduler. Create the shared client with
`Client::<_, 64>::new(transport, 1)?`. Its `Exchange` implementation sends
one request frame and returns the length of the authenticated reply frame
written to the supplied buffer. Give the exchange a deadline. A second
simultaneous caller gets `Busy`.

On the host create one `DeviceGateway` per authenticated device. Here the
gateway answers the check directly using the shared message type.

```rust
use acton_reactive::distributed::DeviceGateway;

fn gateway() -> Result<DeviceGateway<64>, Error> {
    let mut gateway = DeviceGateway::new();
    gateway.register::<Temperature, _, _>(URI, |reading| async move {
        Ok(reading.0 >= 28)
    })?;
    Ok(gateway)
}
```

Pass each authenticated request to `gateway.exchange(frame, &mut out).await?`.
Decode the returned prefix as a `Frame` and seal it before sending it back.
A custom handler must enforce its own deadline. The
[ESP32 monitor](/docs/distributed/esp32-monitor) calls a managed actor and
checks which machine answered each request.

To use the current owner of a hosted actor, call
`register_remote::<R>(remote, timeout)` for a request or
`register_message::<M>(remote, timeout)` for mailbox admission. Implement
the appropriate hosted wire trait as well as `Rpc`. Their operation names
must match. Use `register` for translation between different payload types.
The first call resolves a canonical URI and operation against the device's
allowlist. A URI alone confers no access.

## Budget and recover a device request

Each direction can carry up to `MAX` logical bytes, at most 65,535. Set
the same limit at both ends. A 64-byte frame payload holds 59 bytes of data
plus the fragment header. The client sends fragments in order and fetches
the remaining reply. Resolution has its own bound of 512 URI bytes plus
one length byte and up to 128 operation bytes. Account for both message
buffers, discovery storage and transport state when sizing the device task.

Aliases 1 through 253 identify grants. Alias 255 resolves names. Alias 254
is available for separate application traffic. Keep the gateway alive
with its channel. After reconnecting, advance the nonzero session with
`client.reconnect(next)?`. The next call resolves the route again.
`withdraw::<R>(URI)` invalidates the grant. The client can resolve and
retry once when the gateway confirms the old grant expired before dispatch.

Timeouts and cancellations can leave an operation in progress. Repeating a
pure check is safe. For a mutation, save the command in a
[device outbox](/docs/distributed/transactions) and recover its exact
receipt. Switching a binding alone transfers no actor state.

## Send a host request to the device

This gateway sends a one-byte reading to a sensor actor and expects one
byte containing the highest reading so far. A one-way send of the same type
asks only for a mailbox admission receipt.

```rust
use acton_reactive::{
    distributed::{
        AgentUri, DeliveryError, DeviceLink, DevicePayload, DeviceRequest,
        Export, Node, PeerId, RemoteMessage,
    },
    portable::link::{Route, MAX_PAYLOAD_LEN},
    prelude::*,
};

#[acton_message(wire)]
struct Sample(u8);

impl RemoteMessage for Sample {
    const MESSAGE_TYPE: &'static str = "sensor.sample.v1";
}

impl Request for Sample {
    type Response = u8;
}

impl RemoteRequest for Sample {
    const MESSAGE_TYPE: &'static str = "sensor.sample.v1";
}

impl DevicePayload for Sample {
    fn encode_payload(&self, bytes: &mut [u8; MAX_PAYLOAD_LEN]) -> Result<usize, DeliveryError> {
        bytes[0] = self.0;
        Ok(1)
    }
}

impl DeviceRequest for Sample {
    fn decode_reply(bytes: &[u8]) -> Result<u8, DeliveryError> {
        match bytes {
            [peak] => Ok(*peak),
            _ => Err(DeliveryError::UnexpectedReply),
        }
    }
}

fn publish(
    host: &Node,
    uri: &AgentUri,
    peer: PeerId,
    link: DeviceLink,
    route: Route,
) -> Result<(), DeliveryError> {
    let export = Export::gateway(uri)
        .allow(peer)
        .device_message::<Sample>(link.clone(), route)?
        .device_request::<Sample>(link, route)?;
    host.export(export)
}
```

Pass `DeviceLink::new(session, stream)` a nonzero `NonZeroU32` session
and an owned `futures-io` stream implementing `AsyncRead + AsyncWrite +
Unpin + Send + 'static`. Configure the same session, alias and generation
at both ends. A link allows one outstanding operation. A concurrent call
can return `Busy`. A cancelled or partially completed exchange can retire
the stream, because the next byte may belong to an earlier reply.

## Bind a mailbox on the device

A route has a nonzero 32-bit session, 8-bit alias and 16-bit generation.
The header is 14 bytes, including a nonzero 32-bit correlation number.
The payload holds at most 64 bytes. The host and device agree on what those
bytes mean. Keep the input buffer alive while decoding the borrowed frame.

This small program exercises the one-way path with a frame held in memory.
It depends only on `acton-core` and uses no allocator for the mailbox,
binding or codec.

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

On a real device poll the inbox on the [portable scheduler](/docs/configuration).
Read `HEADER_LEN` bytes, use `frame_len` to bound the remaining read, then
decode the complete frame. For a request, pass a typed `ReplySlot` to
`Binding::ask_in` and encode `frame.reply(payload)` using the original
correlation. Use `try_send` when a full mailbox must reject the operation
without waiting.

## Reconnect a host-initiated stream safely

- Replacing an actor within a session requires `route.next_generation()`
  and `binding.rebind(new_route, handle)`. Retire the alias on exhaustion.
- On disconnect, cancel pending asks and call `binding.disconnect()`.
  Provision a strictly higher session for a fresh link, including across
  device resets. Keep that counter outside volatile firmware state.
- Withdraw and recreate the gateway export with the new link and route.
  A stale or malformed response must never satisfy another caller.

## Exercise the complete path

The first command runs the device example on the host. The second uses
real TLS peers and a byte stream connected to an `acton-core` actor.
The test also injects a stale reply to check stream retirement. The third
command exercises device-initiated requests, route changes, gateway loss
and recovery on a new primary. Ordered journal tests require Unix.

```shell
cargo run --locked -p acton-core --no-default-features --example device_link
cargo nextest run --locked -p acton-reactive --features distributed,portable --test device_gateway_tests
cargo nextest run --locked -p acton-reactive --features ordered,portable --test device_client_tests --test device_durable_tests
```

The workspace also runs the device example in emulated Cortex-M4 and
ATmega328P environments. See `acton-core/examples/device_link` for the
firmware and serial test harness.
