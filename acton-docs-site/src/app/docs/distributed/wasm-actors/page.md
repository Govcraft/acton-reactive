---
title: Wasm actors
nextjs:
  metadata:
    title: Wasm actors
    description: Deploy a Wasm actor once, invoke it with typed messages and recover the module and checkpoint on another worker.
---

Deploy a WebAssembly module to a group of voters and let eligible Acton
workers load it on demand. A replacement can start without a copy of the
module. The caller keeps the same address and typed requests.

## Run the failover example

From the workspace root on Unix, run the following command.

```shell
cargo run --locked -p acton-reactive --no-default-features --features wasm --example mobile_counter
```

The [example](https://github.com/Govcraft/acton-reactive/tree/main/acton-reactive/examples/mobile_counter)
starts three voters, two independent worker runtimes and a caller on
loopback. It uploads the counter once, commits 37, then stops the first
worker. The second worker loads the binary and restores the checkpoint.
A request to add 5 returns 42. The example also sends a one-way reset.

## Define the host contract

The `wasm` feature includes `fleet`, `ordered` and `distributed`. Workers
are hosted Acton processes. They must know the operation names and Rust
wire types. The module supplies the behavior.

```toml
[dependencies]
{% $dep.wasm %}
serde = { version = "1", features = ["derive"] }
anyhow = "1"
```

```rust
use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Node, PeerId, RemoteMessage},
    fleet::{Placement, WasmModule},
    prelude::*,
};
use std::time::Duration;

#[acton_message(wire)]
struct Add(u32);

impl Request for Add {
    type Response = u32;
}

impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "counter.add.v1";
}

#[acton_message(wire)]
struct Reset;

impl RemoteMessage for Reset {
    const MESSAGE_TYPE: &'static str = "counter.reset.v1";
}

fn counter_plan(
    uri: AgentUri,
    voters: [PeerId; 3],
    workers: [PeerId; 2],
    caller: PeerId,
    admin: PeerId,
) -> Result<Placement, DeliveryError> {
    Placement::new(uri, "mobile.counter.v1", voters)
        .wasm()
        .allow(caller)
        .admin(admin)
        .eligible(workers[0])
        .eligible(workers[1])
        .request::<Add>()?
        .message::<Reset>()
}
```

Start the [voters](/docs/distributed/placement) with `create_placement`
for a fresh group or `resume_placement` on restart. Each eligible worker
calls `worker.offer_wasm(&plan)?` and keeps its returned handle. An
administrator must install a binary before the first placement can run.
Use the deployment handle to follow the transition from `AwaitingModule`
through `Waiting` to `Running`.

## Check the module and deploy it

The counter source is [counter.wat](https://github.com/Govcraft/acton-reactive/blob/main/acton-reactive/examples/mobile_counter/counter.wat).
The example uses `wat::parse_str` to convert the text into binary bytes.
The runtime accepts a Wasm binary. A local turn lets you check the wire
contract and restore behavior before sending the binary to the group.

```rust
fn check_counter(bytes: &[u8]) -> Result<(), DeliveryError> {
    let module = WasmModule::compile(bytes)?;
    let (first, state) = module.ask(&Add(37), &[])?;
    let (second, state) = module.ask(&Add(5), &state)?;
    assert_eq!((first, second), (37, 42));
    let cleared = module.send(&Reset, &state)?;
    assert_eq!(module.ask(&Add(0), &cleared)?.0, 0);
    Ok(())
}

async fn install(
    admin: &Node,
    caller: &Node,
    plan: &Placement,
    bytes: &[u8],
) -> anyhow::Result<u32> {
    let timeout = Duration::from_secs(15);
    let deployment = admin.deployment(plan)?;
    deployment.deploy(bytes).await?;
    deployment.wait_running(timeout).await?;
    let counter = caller.placed_actor(plan)?;
    counter.wait_available(timeout).await?;
    Ok(counter.ask(Add(5)).await?)
}
```

Deployment stages the binary on voters and requires a durable majority
before installing its digest. Keep the adjacent `.modules` data with each
voter journal. The worker verifies the module against the installed
digest. Only administrators may deploy code. An upgrade preserves the last
committed state bytes, so the new version must understand the old encoding.

## Implement the guest interface

Each turn starts with fresh memory. Export `memory` and two functions.

| Export | Contract |
| --- | --- |
| `acton_buffer_v1() -> i32` | Return the start of 65,536 writable bytes in linear memory. |
| `acton_handle_v1(i32, i32, i32, i32) -> i64` | Accept the operation, wire name length, JSON length and previous state length. Return the packed output lengths. |

1. Read the wire name, JSON payload and opaque state consecutively at the
   buffer address. Lengths count bytes. The initial state is empty.
2. Interpret operation zero as a send and one as a request. Overwrite the
   buffer with a JSON reply followed by the new state. Sends use JSON `null`.
3. Return the reply length in the low 32 bits and the state length in the
   high 32 bits. The host checks lengths and decodes typed replies.

## Handle limits and failures

| Resource | Limit |
| --- | --- |
| Wasm binary | 128 KiB |
| Linear memory | 2 MiB |
| Table | One table of up to 1,024 elements |
| State | 4,096 bytes |
| Execution | 2,000,000 fuel units per turn and a recursion depth of 64 |

The host rejects imports and start functions. Provide external inputs
explicitly in the message. A trap or fuel exhaustion discards the proposed
turn. Handle `DeliveryError::GuestTrap` and use the previous committed
checkpoint for subsequent work. A transport timeout can still leave an
unknown outcome. See [distributed supervision](/docs/distributed/placement)
for recovery and retry guidance.

```shell
cargo nextest run --locked -p acton-reactive --features wasm --test wasm_tests
```
