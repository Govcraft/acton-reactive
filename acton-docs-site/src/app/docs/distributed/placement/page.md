---
title: Distributed supervision
nextjs:
  metadata:
    title: Distributed supervision
    description: Give a managed actor a stable address and restore its committed state on another eligible worker.
---

A checkout counter can keep the same address when its worker disappears.
With `fleet`, a group of voters records the assignment, workers offer the
actor implementation, and clients ask the current owner through a stable
URI. The voters use the [ordered journal](/docs/distributed/durable-actors)
on Unix.

```toml
[dependencies]
{% $dep.fleet %}
serde = { version = "1", features = ["derive"] }
anyhow = "1"
```

## Decide what can move

| If you need | Choose |
| --- | --- |
| A supervised child restarted by its parent | [Local supervision](/docs/advanced/custom-supervision) and `Export::supervised` for remote callers |
| A managed actor placed on a different host | `Placement` with a native factory on each eligible worker |
| Code and state that travel together | [Wasm workers](/docs/distributed/wasm-actors) |
| Deduplicated state changes and outgoing commands | [Transactional delivery](/docs/distributed/transactions) |

A worker is eligible when the plan names its peer ID and it advertises
a matching offer. A reachable machine without an offer cannot run this
actor. Connect the voters to one another and to workers and callers using
[authenticated nodes](/docs/distributed/connecting-nodes).

## Define the contract

Give all participants the same canonical address, version label, operation
names, checkpoint arguments, grants and peer sets. A change to the contract
defines another placement group. Voters form a fixed odd set of 3 to 31
distinct identities. Workers may also serve as voters. Separate the roles
when losing one worker should leave all voters available.

```rust
use acton_reactive::{
    distributed::{AgentUri, DeliveryError, Node, PeerId},
    fleet::{Activation, Placement, WorkerHandle},
    prelude::*,
};
use std::time::Duration;

#[acton_message(wire)]
struct Add(u64);

impl Request for Add {
    type Response = u64;
}

impl RemoteRequest for Add {
    const MESSAGE_TYPE: &'static str = "counter.add.v1";
}

#[acton_message(wire)]
struct Read;

impl Request for Read {
    type Response = u64;
}

impl RemoteRequest for Read {
    const MESSAGE_TYPE: &'static str = "counter.read.v1";
}

fn plan(
    uri: AgentUri,
    voters: [PeerId; 3],
    workers: [PeerId; 2],
    caller: PeerId,
    administrator: PeerId,
) -> Result<Placement, DeliveryError> {
    Placement::new(uri, "counter.v1", voters)
        .eligible(workers[0])
        .eligible(workers[1])
        .allow(caller)
        .admin(administrator)
        .request::<Add>()?
        .checkpoint(Read)
}
```

`allow` grants the published actor operations. `admin` grants inspection,
relocation, suspension and resumption. Register additional one-way operations
with `message::<M>()`. The checkpoint request stays local unless you also
publish it with `request::<Read>()`.

## Offer the native actor

Install this factory on each eligible worker. Acton calls it when assigning
an instance. Restore the last committed checkpoint before registering
handlers. Use a serialized checkpoint handler so that the read observes
prior writes.

```rust
#[acton_actor]
struct Counter {
    total: u64,
}

fn offer(worker: &Node, plan: &Placement) -> std::io::Result<WorkerHandle> {
    worker.offer(plan, |activation: &Activation, actor: &mut ManagedActor<Idle, Counter>| {
        actor.model.total = activation.restore::<u64>()?.unwrap_or_default();
        actor.mutate_on::<Add>(|actor, ctx| {
            actor.model.total = actor.model.total.saturating_add(ctx.message().0);
            let total = actor.model.total;
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(total).await })
        });
        actor.mutate_on::<Read>(|actor, ctx| {
            let total = actor.model.total;
            let reply = ctx.reply_envelope();
            Reply::pending(async move { reply.send(total).await })
        });
        Ok(())
    })
}
```

Hold each `WorkerHandle` while the offer should remain available. This
factory runs as native code on the worker. It can restore at most 6 KiB
of serialized JSON. Without `checkpoint` a replacement starts from its
factory's initial state. Only changes captured through a successful placed
operation become part of the placement checkpoint.

## Start the voters and make a call

Each voter calls `node.create_placement(&plan, path).await?` with a fresh
local journal. Retain the `PlacementHandle`. Restart the same identity with
`resume_placement`. Use `replace_placement` for a lost copy when the
remaining voters retain a majority and the old writer is fenced off.

```rust
async fn increment(
    caller: &Node,
    admin: &Node,
    plan: &Placement,
) -> anyhow::Result<u64> {
    let timeout = Duration::from_secs(15);
    let deployment = admin.deployment(plan)?;
    let running = deployment.wait_running(timeout).await?;
    println!("Worker {:?} owns epoch {}", running.worker, running.epoch);
    let counter = caller.placed_actor(plan)?;
    counter.wait_available(timeout).await?;
    Ok(counter.ask(Add(5)).await?)
}
```

`placed_actor` limits lookup to the designated voters. Keep the same
reference across worker changes. A worker failure, a failed activation
or the actor exiting can trigger a new assignment. While the group is
choosing an owner, a request can return `Unavailable` or time out.

## Move or suspend the actor

- `deployment.status().await?` returns the primary, view, epoch, worker and phase.
- `deployment.relocate(peer).await?` requests an eligible host. Wait for
  `deployment.wait_for(timeout, |s| s.worker == Some(peer)).await?` before
  relying on the new assignment.
- `deployment.stop().await?` records a suspension. `start().await?` enables
  the actor again. Use `wait_running` to wait for the next activation.

The voters commit an assignment and admit a specific operation. Before a
worker executes it, the worker checks majority evidence for the assignment
and call. Completion and the optional checkpoint require a majority before
a successful reply. A minority cannot authorize new work. A liveness
timeout alone grants no authority.

An interrupted caller may have missed a successful reply. Treat the result
as unknown. Provide idempotency keys for retries and use the activation
epoch to fence external resources that support it. An earlier native
handler may still be finishing work when another worker takes over.

Run the worker-loss, partition and restart checks in the repository.

```shell
cargo nextest run --locked -p acton-reactive --features fleet --test fleet_tests
```
