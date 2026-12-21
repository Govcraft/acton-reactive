---
title: Device links
nextjs:
  metadata:
    title: Device links
    description: Forward typed messages to a bounded mailbox on a device using a trusted gateway and fixed-size frames.
---

Keep the certificate chain, public URI and authorization rules on a
gateway. The device needs a typed mailbox, a compact route and a small
frame buffer. Use `acton-core` directly on firmware without `std`.
On the host, enable both `distributed` and `portable`.

```shell
cargo add acton-reactive@11 --features distributed,portable
cargo add serde --features derive
```

A remote caller connects to the [authenticated gateway](/docs/distributed/connecting-nodes).
The gateway maps an authorized operation to a provisioned route and encodes
its payload. The device verifies the route and correlation before replying.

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
cargo add acton-core@11 --no-default-features --features secure-link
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

## Define the gateway codec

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

## Reconnect safely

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
The test also injects a stale reply to check stream retirement.

```shell
cargo run --locked -p acton-core --no-default-features --example device_link
cargo nextest run --locked -p acton-reactive --features distributed,portable --test device_gateway_tests
```

The workspace also runs the device example in emulated Cortex-M4 and
ATmega328P environments. See `acton-core/examples/device_link` for the
firmware and serial test harness.
