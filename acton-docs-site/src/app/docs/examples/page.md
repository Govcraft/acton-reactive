---
title: Examples
nextjs:
  metadata:
    title: Examples
    description: Learn from working code. Each example demonstrates specific patterns and concepts.
---

Learn from working code. Each example demonstrates specific patterns and concepts.

{% quick-links %}

{% quick-link title="Basic Actor" icon="installation" href="#basic-actor" description="State, messages, handlers, replies" /%}

{% quick-link title="Lifecycle Hooks" icon="presets" href="#lifecycle-hooks" description="Startup and shutdown timing" /%}

{% quick-link title="Broadcasting" icon="plugins" href="#broadcast-messaging" description="Pub/sub with the broker" /%}

{% quick-link title="Fruit Market" icon="theming" href="#fruit-market" description="Multi-actor coordination" /%}

{% quick-link title="IPC Fruit Market" icon="lightbulb" href="#ipc-fruit-market" description="Multi-process POS system" /%}

{% quick-link title="IPC Multi-Service" icon="lightbulb" href="#ipc-multi-service" description="Service routing with dashboard" /%}

{% quick-link title="RGB Keyboard" icon="lightbulb" href="#rgb-keyboard" description="Advanced 6-process IPC" /%}

{% /quick-links %}

---

## Standalone scheduling

Run these commands from the workspace root. Only the final two rows
exercise optional integrations.

| Command | What to look for |
| --- | --- |
| `cargo run -p acton-reactive --example standalone_managed` | A supervised actor, an independent task, a timer, a typed request and clean shutdown |
| `cargo run -p acton-core --no-default-features --example standalone` | Two actors and a client reuse the same fixed storage twice |
| `cargo run -p acton-core --no-default-features --example addressed` | A public address resolves to a live mailbox and fails after restart |
| `cargo run --release -p acton-reactive --example turn_budget` | The number of turns a busy actor can take before yielding |
| `cargo run -p acton-tokio --example context` | Acton tasks exchange packets using Tokio I/O |
| `cargo run -p acton-embassy --example embassy` | An Acton handler borrows an Embassy channel |

The [execution architecture](https://github.com/Govcraft/acton-reactive/blob/main/acton-executor/ARCHITECTURE.md)
covers scheduler ownership, cancellation and device storage.

## Distributed actors and devices

Use the following commands from a workspace checkout. The network examples
generate temporary credentials and bind to loopback. Run the two journal
examples on Unix.

| Command | Result |
| --- | --- |
| `cargo run -p acton-reactive --features distributed --example distributed_counter` | A reporter sends to a remote counter and reads back 42. Use [two hosts](/docs/distributed/connecting-nodes#run-the-actors-on-separate-machines) with `serve` and `report`. |
| `cargo run -p acton-reactive --features ordered --example ordered_failover` | Stop the primary and retry the first operation without double-counting. |
| `cargo run -p acton-reactive --features crdt --example offline_counter` | Reopen an isolated journal and converge on a total of 7. |
| `cargo run -p acton-reactive --features wasm --example mobile_counter` | [Deploy a Wasm counter](/docs/distributed/wasm-actors) and recover its value on a second worker. |
| `make emulate-esp32c6` | [Boot an ESP32-C6 in emulation](/docs/distributed/esp32-monitor) and verify queued readings after Wi-Fi loss. |
| `cargo run -p acton-core --no-default-features --example device_link` | Decode a bounded frame and route it to a portable actor. |

See [Connecting nodes](/docs/distributed/connecting-nodes), [Durable actors](/docs/distributed/durable-actors)
and [Device links](/docs/distributed/device-links) for the matching protocols.

## Basic Actor

**Location:** `examples/basic/main.rs`

Demonstrates fundamental actor concepts: state management, message handling, and request-reply patterns.

```rust
#[acton_actor]
struct BasicActorState {
    some_state: usize,
}

#[acton_message]
struct PingMsg;

#[acton_message]
struct PongMsg;

actor_builder
    .mutate_on::<PingMsg>(|actor, ctx| {
        actor.model.some_state += 1;
        let reply = ctx.reply_envelope();
        Reply::pending(async move {
            reply.send(PongMsg).await;
        })
    })
    .mutate_on::<PongMsg>(|actor, _| {
        actor.model.some_state += 1;
        Reply::ready()
    })
    .after_stop(|actor| {
        assert_eq!(actor.model.some_state, 2);
        Reply::ready()
    });
```

```bash
cargo run --example basic
```

---

## Lifecycle Hooks

**Location:** `examples/lifecycles/main.rs`

Shows all four lifecycle hooks and their execution order.

```rust
actor
    .before_start(|_| {
        println!("Preparing...");
        Reply::ready()
    })
    .after_start(|_| {
        println!("Ready!");
        Reply::ready()
    })
    .before_stop(|_| {
        println!("Finishing up...");
        Reply::ready()
    })
    .after_stop(|actor| {
        println!("Final state: {:?}", actor.model);
        Reply::ready()
    });
```

**Execution order:**
```mermaid
flowchart LR
    A["before_start"] --> B["message loop"] --> C["after_start"] --> D["processing"] --> E["before_stop"] --> F["after_stop"]
```

```bash
cargo run --example lifecycles
```

---

## Broadcast Messaging

**Location:** `examples/broadcast/main.rs`

Demonstrates pub/sub messaging using the broker.

```mermaid
flowchart TB
    App[Main Application] -->|broadcast| Broker[ActorBroker]
    Broker --> DC[DataCollector]
    Broker --> Agg[Aggregator]
    Broker --> Pr[Printer]
```

```rust
let broker = runtime.broker();

// Subscribe before starting
data_collector.handle().subscribe::<NewData>().await;
aggregator.handle().subscribe::<NewData>().await;
printer.handle().subscribe::<StatusUpdate>().await;

// Broadcast - all subscribed actors receive
broker.broadcast(NewData(5)).await;
```

```bash
cargo run --example broadcast
```

---

## Configuration

**Location:** `examples/configuration/main.rs`

Shows how to load and use configuration files from XDG locations.

```bash
cargo run --example configuration
```

See [Configuration](/docs/configuration) for the full configuration guide.

---

## Fruit Market

**Location:** `examples/fruit_market/`

A complete multi-actor application showing real-world patterns.

**Components:**
- **Cart Actor**: Manages shopping cart items
- **Register Actor**: Handles checkout
- **Price Service**: Provides price lookups
- **Printer Actor**: Displays receipts

**Patterns demonstrated:**
- Multi-actor coordination
- Actor-to-actor messaging
- Complex state management
- Request-reply across actors

```bash
cargo run --example fruit_market
```

---

## IPC Examples

These examples require the `ipc` feature. See [IPC Setup](/docs/ipc-setup) for configuration details.

### IPC Basic

Foundation example for IPC setup and type registration.

```bash
cargo run --example ipc_basic --features ipc
```

### IPC Bidirectional

Request-response patterns over IPC with multiple services.

```bash
# Terminal 1
cargo run --example ipc_bidirectional_server --features ipc

# Terminal 2
cargo run --example ipc_bidirectional_client --features ipc
```

### IPC Streaming

Multi-frame streaming responses (countdowns, pagination).

```bash
# Terminal 1
cargo run --example ipc_streaming_server --features ipc

# Terminal 2
cargo run --example ipc_streaming_client --features ipc
```

### IPC Subscriptions

Push notifications via broker subscriptions.

```bash
# Terminal 1
cargo run --example ipc_subscriptions_server --features ipc

# Terminal 2
cargo run --example ipc_subscriptions_client --features ipc
```

### IPC Client Libraries

Polyglot clients in Python, Node.js (TypeScript), and Deno.

```bash
# Terminal 1
cargo run --example ipc_client_libraries_server --features ipc

# Terminal 2 — Python
cd acton-reactive/examples/ipc_client_libraries/python && python example_client.py
# or Node.js
cd acton-reactive/examples/ipc_client_libraries/nodejs && npm install && npm run example
# or Deno
cd acton-reactive/examples/ipc_client_libraries/deno && deno task example
```

### IPC Fruit Market

**Location:** `examples/ipc_fruit_market/`

A multi-process point-of-sale system demonstrating advanced IPC patterns.

```mermaid
flowchart TB
    subgraph Server["Server Process"]
        PS[PriceService Actor]
        Broker[Message Broker]
    end
    KC[Keyboard Client] -->|ScanItem| PS
    PS -->|broadcast| Broker
    Broker -->|ItemScanned| DC[Display Client]
    Broker -->|PriceUpdate| DC
```

**Components:**
- **Server**: Central coordinator with PriceService actor
- **Keyboard Client**: Raw input capture, fire-and-forget commands
- **Display Client**: Reactive terminal UI with cart state

**Patterns demonstrated:**
- Fire-and-forget commands
- Push subscriptions
- Broker broadcasting
- State synchronization across processes

```bash
# Using tmux launcher (recommended)
cd acton-reactive/examples/ipc_fruit_market
./start.sh

# Or manually in 3 terminals:
cargo run --example ipc_fruit_market_server --features ipc
cargo run --example ipc_fruit_market_display --features ipc
cargo run --example ipc_fruit_market_keyboard --features ipc
```

### IPC Multi-Service

**Location:** `examples/ipc_multi_service/`

Multiple actors via IPC, each providing a different service, with a real-time dashboard.

**Services:**
| Service | Description |
|---------|-------------|
| **counter** | Tracks increments/decrements |
| **logger** | Accepts log messages |
| **config** | Key-value configuration store |

**Features:**
- IPC routing to services by logical name
- Real-time terminal dashboard
- Listener statistics monitoring
- Heartbeat/ping for connection health

```bash
# Terminal 1 - Server with dashboard
cargo run --example ipc_multi_service_server --features ipc

# Terminal 2 - Client
cargo run --example ipc_multi_service_client --features ipc
```

### RGB Keyboard

**Location:** `examples/rgb_keyboard/`

Advanced IPC example with multiple patterns working together for a colorful keyboard visualization.

```mermaid
flowchart TB
    Input[Input Client] -->|Keystroke| Server[RGB Server]
    Server -->|ColorRequest| R[R Client]
    Server -->|ColorRequest| G[G Client]
    Server -->|ColorRequest| B[B Client]
    R -->|ColorResponse| Server
    G -->|ColorResponse| Server
    B -->|ColorResponse| Server
    Server -->|ColoredChar| Output[Output Client]
```

**Components (6 processes):**
- **Server**: Central hub correlating RGB responses
- **R/G/B Clients**: Subscribe to requests, generate random color values
- **Input Client**: Captures keystrokes
- **Output Client**: Displays characters with true RGB colors

**Patterns demonstrated:**
- Fire-and-forget (input → server)
- Broadcast/subscription (server → color clients)
- Request-response with correlation IDs
- Push notifications (server → output)

```bash
# Using tmux launcher (recommended)
cd acton-reactive/examples/rgb_keyboard
./start.sh

# Or manually in 6 terminals (see README)
```

---

## Quick Reference

| Example | Pattern | Key Concepts |
|---------|---------|--------------|
| basic | Direct messaging | State, replies, assertions |
| lifecycles | Lifecycle hooks | Hook timing |
| broadcast | Pub/Sub | Broker, subscriptions |
| configuration | Config loading | XDG paths, TOML |
| fruit_market | Multi-actor | Coordination, real-world |
| ipc_basic | IPC foundation | Type registry, wire protocol |
| ipc_bidirectional | Request-response | Multi-service IPC |
| ipc_streaming | Streaming | Multi-frame responses |
| ipc_subscriptions | Push notifications | Broker subscriptions over IPC |
| ipc_client_libraries | Polyglot | Python, Node.js clients |
| ipc_fruit_market | Multi-process POS | Fire-and-forget, push, broadcast |
| ipc_multi_service | Service routing | Multiple actors, dashboards |
| rgb_keyboard | Advanced IPC | Correlation, 6-process coordination |

---

## Running Examples

```bash
# List all examples
cargo run --example

# Run core examples
cargo run --example basic
cargo run --example lifecycles
cargo run --example broadcast
cargo run --example fruit_market

# IPC examples need the feature flag
cargo run --example ipc_basic --features ipc
```
