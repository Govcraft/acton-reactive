# Replicated state in Acton Reactive 12

| Requirement | Feature | Success means |
|---|---|---|
| Competing writers must agree, such as reserving a seat | `ordered` | A majority persisted the ordered change |
| Nodes must write offline, such as counting local readings | `crdt` | This node persisted its state |
| Applications using both policies | `durable` | The chosen actor policy determines the acknowledgement |

Each feature includes `distributed`. Start [authenticated nodes](distributed.md)
first. The snippets use `serde` 1 with `derive` and `anyhow` 1. The built-in
journal requires Unix, an existing private directory and storage supporting
locks, atomic replacement and directory sync. Give each local actor a
distinct path. Reserve its adjacent `.lock` and `.tmp` files. Keep the
returned handle alive for as long as the actor should run.

## Ordered commands

Use a deterministic `Default` and `apply`. Replicas can execute the same
transition during normal operation and recovery. Put observations in the
command and record time and randomness as `RecordedInput`. Use an explicit
reply for rejected business operations. Keep I/O and side effects outside
the transition and deduplicate external effects separately.

```rust
use acton_reactive::{
    distributed::{AgentUri, Node, PeerId, RemoteRequest},
    durable::{DurableActor, DurableRequest, RecordedInput, ReplicaConfig, ReplicaHandle},
    prelude::*,
};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};

#[acton_message(wire)]
struct Add(u64);

impl Request for Add {
    type Response = (u64, u64);
}

impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "example.add.v1";
}

#[derive(Default, Serialize, Deserialize)]
struct Meter(u64);

impl DurableActor for Meter {
    const SCHEMA: &'static str = "example.meter.v1";
    type Command = Add;
    type Reply = (u64, u64);

    fn apply(&mut self, command: Add, input: RecordedInput) -> Self::Reply {
        self.0 = self.0.saturating_add(command.0);
        (self.0, input.tick)
    }
}
```

Choose a fixed odd group of at least three distinct voters. Configure
direct peer connectivity, the same canonical URI, voter set, schema and
authorized clients on each voter. Each voter owns a distinct identity.
Call this once per voter when creating a fresh group.

```rust
async fn start_meter(
    node: &Node,
    uri: &AgentUri,
    voters: [PeerId; 3],
    caller: PeerId,
    path: PathBuf,
) -> std::io::Result<ReplicaHandle<Meter>> {
    let settings = ReplicaConfig::new(uri.clone(), voters, path).allow(caller);
    node.create_replica::<Meter>(settings).await
}
```

The initial primary follows from the address and roster. A reachable
majority can install a new view. The minority cannot confirm new writes.
Observe `status()` or `wait_for` on each replica. Give clients access to
all voters and use the typed client so retries can follow a primary change.

```rust
async fn record(
    client: &Node,
    uri: &AgentUri,
    voters: [PeerId; 3],
) -> anyhow::Result<()> {
    let meter = client.durable_actor::<Meter>(uri, voters)?;
    let request = DurableRequest::new(1, Add(21))
        .with_input(RecordedInput { tick: 42, seed: 7 });
    let timeout = Duration::from_secs(10);
    let first = meter.ask(request.clone(), timeout).await?;
    assert_eq!(first, (21, 42));
    assert_eq!(meter.ask(request, timeout).await?, first);
    Ok(())
}
```

- Use one sequence per authenticated caller and actor, starting at 1.
  Serialize callers sharing a certificate. Save the exact request before
  sending when the client must also survive crashes.
- If the outcome is uncertain, retry the same command with the same
  sequence, tick and seed. Only the last committed reply per caller is
  retained. A changed retry yields `Conflict`. A gap or older sequence
  yields `OutOfOrder`. Increment only once the result is known.
- Plan for one speculative command at a time. Allow up to 8 KiB per
  encoded change including its proof, and 32 KiB for state and retained
  replies combined. Keep serialized state JSON-compatible, finite and
  within 96 levels of nesting. Compaction runs every eight commits.
- On restart use `node.resume_replica::<Meter>(settings).await?` on
  the same verified journal. After a full outage resume an intact majority.
  If a disk is lost, fence the old writer and use `replace_replica` on
  a fresh path with the same identity and a strictly newer generation.
  Record generations outside that disk. A replacement stays nonvoting
  until a live quorum supplies its state. Keep one writer per identity.
- Plan for crashes of trusted replicas. A failed journal write stops that
  replica. Investigate errors before resuming. Never initialize a new group
  as an automatic fallback for missing or corrupt history.

## Offline updates

Use a separate module for this example. Configure 2 to 128 members.
The local result can precede contact with any peer.

```rust
use acton_reactive::{
    distributed::{AgentUri, Node, PeerId},
    durable::{GrowOnlyCounter, MergeConfig, MergeHandle},
};
use std::path::PathBuf;

async fn start_counter(
    node: &Node,
    uri: AgentUri,
    members: [PeerId; 2],
    path: PathBuf,
) -> anyhow::Result<MergeHandle<GrowOnlyCounter>> {
    let settings = MergeConfig::new(uri, members, path);
    let counter = node.create_merge_actor::<GrowOnlyCounter>(settings).await?;
    let local = counter.update(3).await?;
    assert_eq!(local.state.contribution(node.id()), 3);
    Ok(counter)
}
```

Use `resume_merge_actor` to reopen existing state. `current()` returns a
local snapshot. `wait_for` can observe convergence after reconnection.
A second `update(3)` increments a second time. Receiving the same state
twice leaves the total unchanged. Losing the only copy before sync loses
those increments. Never reset a writer to zero under a reused identity.

A custom `MergeActor` implements `apply`, `merge` and `valid`. Require
monotonic updates and associative, commutative, idempotent merges.
Exercise reorderings, duplicates, partitions and restarts. The encoded
state limit is 64 KiB.

## Select the recovery point

When the caller must survive a restart before contact, use a
`DurableInbox`. When the actor must forward a command with a committed
state change, implement `DurableActor::emit`. Read
[transactional delivery](transactions.md) for routing and recovery.
To assign an actor to another worker under a stable URI, use
[distributed supervision](placement.md) with native or Wasm state.

## Exercise failures from the workspace

```sh
cargo run --locked -p acton-reactive --features ordered --example ordered_failover
cargo run --locked -p acton-reactive --features crdt --example offline_counter
cargo nextest run --locked -p acton-reactive --features durable --test durable_tests --test merge_tests
ACTON_SIMULATION_SEEDS=1024 cargo nextest run --locked -p acton-reactive --features ordered --lib durable::simulation
```
