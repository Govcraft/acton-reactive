---
title: Installation
nextjs:
  metadata:
    title: Installation
    description: Install Acton 11, select features for your application and start the native runtime.
---

Install Acton 11 from crates.io. If your application already uses Acton 10,
start with the [migration guide](/docs/reference/migration-guide).

## Prerequisites

You need:

- **A recent stable Rust toolchain** (Rust 2021 edition)
- **Cargo** (comes with Rust)

If you don't have Rust yet, visit [rustup.rs](https://rustup.rs). The default options work fine.

{% callout title="New to Rust?" %}
Acton Reactive is designed to make concurrent programming approachable. We explain Rust concepts as we go.
{% /callout %}

## Add Acton Reactive to Your Project

To create a new project, run

```shell
cargo new my-first-actor
cd my-first-actor
cargo add acton-reactive@11
```

In an existing project, run

```shell
cargo add acton-reactive@11
```

For asynchronous actor tests, run `cargo add --dev acton_test@11`.
The [testing guide](/docs/building-apps/testing-actors) shows how to
set up an isolated Acton runtime for each test.

The managed runtime is part of the `acton-reactive` dependency. `#[acton_main]` starts it
and the prelude exposes `runtime`. For `no_std` firmware, start with
[portable actors](/docs/configuration) and depend on `acton-core` directly.

## Select only the features you need

| Application | Feature or crate |
| --- | --- |
| Hosted actors, timers, supervision and ordinary futures | `acton-reactive` with its default panic isolation |
| Local processes on Unix | [`ipc` or `ipc-messagepack`](/docs/ipc-setup) |
| Authenticated typed messages between machines | [`distributed`](/docs/distributed/connecting-nodes) |
| Ordered writes with majority acknowledgement | [`ordered`](/docs/distributed/durable-actors) |
| Local writes that merge after reconnecting | [`crdt`](/docs/distributed/durable-actors) |
| Both replication policies | `durable` |
| Persist requests and outgoing commands | [`ordered`](/docs/distributed/transactions) |
| Restart a managed actor on another worker | [`fleet`](/docs/distributed/placement) |
| Deploy a module with portable state | [`wasm`](/docs/distributed/wasm-actors) |
| A hosted gateway to a bounded device mailbox | [`distributed,portable`](/docs/distributed/device-links) |
| Authenticated device datagrams | [`acton-core` with `secure-link`](/docs/distributed/esp32-monitor) |
| Firmware without `std` | `acton-core` with default features disabled |
| Only a future scheduler | `acton-executor` with fixed storage, or with `std` for a hosted runtime |

Add a feature with `cargo add acton-reactive@11 --features ordered`, for
example. Both replication policies include `distributed`. The `fleet` feature
includes `ordered` and `wasm` includes `fleet`. The built-in
journal needs a Unix host. For `#[acton_message(wire)]` or
`#[acton_message(ipc)]`, also run `cargo add serde --features derive`.
See [Integration](/docs/advanced/integration) for optional adapters.

## Build for WASI

The same application runs as a WebAssembly module on `wasm32-wasip1`.
Use the default features or `portable`.

```shell
rustup target add wasm32-wasip1
cargo build --target wasm32-wasip1
wasmtime target/wasm32-wasip1/debug/my-first-actor.wasm
```

A WASI module has no threads. Plan for these differences.

| On a native host | In a WASI module |
| --- | --- |
| A worker pool polls actors | The thread inside `#[acton_main]` or `runtime::block_on` polls every actor and timer |
| `worker_threads` sizes the pool | The count is ignored |
| A handler panic is caught and logged | A panic stops the whole module |
| `ipc`, `distributed` and the features built on them are available | They do not build for this target |

Report an expected failure as an error from a `try_mutate_on` or
`try_act_on` handler instead of panicking.

## Verify It Works

Replace the contents of `src/main.rs` with:

```rust
use acton_reactive::prelude::*;

#[acton_main]
async fn main() {
    println!("Acton Reactive is ready!");
}
```

Run it:

```shell
cargo run
```

You should see:

```
Acton Reactive is ready!
```

{% callout type="note" title="First Build Takes a Moment" %}
The first compile downloads and builds dependencies. Subsequent builds are much faster.
{% /callout %}

## What Just Happened?

That example introduced two things:

1. **`use acton_reactive::prelude::*`** — Imports everything you need from Acton Reactive. The prelude pattern saves you from importing dozens of individual items.

2. **`#[acton_main]`** — Sets up the async runtime that actors need. Use this instead of the standard `fn main()` for Acton Reactive applications.

These concepts will make more sense as you build your first actor.

---

## Next Step

You're set up. Let's build something.

Build [your first actor](/docs/quick-start/your-first-actor).
