---
title: Durable actors
nextjs:
  metadata:
    title: Durable actors
    description: Choose majority commits or offline updates and recover a durable Acton actor after a process or node fails.
---

Choose the acknowledgement your application needs. For a reservation,
two nodes must agree on which customer got the last seat. A sensor count
can advance on each disconnected node and converge later.

| Decision | `ordered` | `crdt` |
| --- | --- | --- |
| What does a successful write mean? | A majority persisted the ordered change. | This node persisted the updated state. |
| What happens during a partition? | A reachable majority can elect a primary. A minority cannot confirm a new command. | Each live member can keep writing. |
| Who can write? | An authorized client through the primary | A local caller through a `MergeHandle` |
| How does recovery work? | Restore a verified snapshot, replay the log and reconcile with peers. | Reopen local state and merge it with peers after reconnecting. |
| What does the actor implement? | A deterministic state transition | An update that advances state and a merge operation that tolerates duplicates |

Both features enable [authenticated nodes](/docs/distributed/connecting-nodes).
Choose one or use `durable` for both. The built-in journal requires a Unix
host with file locks, atomic replacement and directory synchronization.
Use a private existing directory on local storage. Ordinary managed actors
keep their in-memory behavior.

```toml
[dependencies]
{% $dep.durable %}
serde = { version = "1", features = ["derive"] }
anyhow = "1"
```

## Run both failure cases

From the workspace root on Unix, run each example with just its own feature.
They generate credentials and journals in temporary storage.

```shell
cargo run --locked -p acton-reactive --no-default-features --features ordered --example ordered_failover
cargo run --locked -p acton-reactive --no-default-features --features crdt --example offline_counter
```

The first program commits 21, stops the primary, retries the original
command and adds 13. Both surviving journals reach log position two with
a total of 34. The second program increments separate counters by 3 and 4.
It restarts one writer and connects it to the other. Both report 7.

## Define a deterministic transition

The same command may run on the primary, a backup and a recovering process.
Keep `Default` and `apply` deterministic and free of external effects. Record
time and entropy at the caller. Include other observations, such as a
completed lookup, in the command. Represent a domain rejection as a typed
reply and leave the state unchanged.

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

`tick` and `seed` are caller-defined numbers. `DurableRequest::new` defaults
both to zero. A transition that calls a payment service, sends another
message or reads a system clock could repeat that action or diverge.
Handle external effects separately and give them their own idempotency keys.

## Start the voters

Configure the same odd set of at least three distinct peer IDs and the same
authorized clients on every voter. Give each voter its own persistent path.
For three voters, connect each pair and let the external client reach all
three. The address determines the initial primary independently of the order
in which the IDs were configured. Backups reserve the address so another
local export cannot prevent a takeover.

Add the next two functions to the same module as `Meter`.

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

Use `create_replica` once per voter for a new group. Retain the returned
handle. Dropping its last clone stops that replica. Observe `status()` or
use `wait_for` to follow the view, primary and committed log position.
The protocol tolerates crash failures. It assumes all voters run trusted,
compatible code and each voting identity has one live writer.

Use `handle.checkpoint()?` to read local committed state, status and the
local caller's last sequence at the same log position. A recovering or
partitioned voter can lag the primary. Submit a new command through the
primary when the read needs a fresh majority decision.

For a group accepting only local submissions by voters, configure
`ReplicaConfig::local_only()` and submit through the primary's
`ReplicaHandle`. This mode excludes `allow`, `allow_device` and `receive_from`. The
replication traffic still uses authenticated sessions and a majority.

## Retry across a primary change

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

The typed client binds the canonical address, schema, command type and
voter set. It can try the same command across eligible peers while an
isolated former primary still advertises the address.

1. Start at sequence 1 for each actor and authenticated caller. Serialize
   commands from callers sharing one certificate.
2. Save the exact command, sequence and inputs before sending if the caller
   must survive a crash. An elapsed deadline leaves the outcome uncertain.
3. Retry that same request until the result is known. The latest committed
   reply for that caller is retained across failover and compaction.
4. Advance by one after receiving the reply. Reusing the latest sequence
   with different input returns `Conflict`. A gap or an older sequence
   returns `OutOfOrder`.

A reply proves a committed actor transition. It gives no delivery guarantee
for effects in another system. A generic `RemoteActor::ask` makes one
attempt and can encounter ambiguous advertisements.

A client that can restart mid-request can use a [durable inbox](/docs/distributed/transactions)
to persist its input and pending reply. An ordered actor can also commit
outgoing work with its state using `emit` and `Outbox`.

## Keep one device identity through a gateway change

Enable `ordered,portable` on the host. For each writer, provision a
stable 16-byte `Scope`. Give every voter the same gateway identities for
that scope **before creating the journal**. Use
`config.allow_device(scope, [gateway_a, gateway_b])?`. An ordinary `allow`
grant does not authorize device traffic. Each scope takes one of the 128
ordered caller slots. Every listed gateway can act for that device.

Authenticate the device independently at either gateway. Bind that channel
to its provisioned scope. Obtain a `DurableClient` from
`node.durable_actor::<A>(uri, voters)?`, then call
`gateway.register_durable(client, scope, timeout)?`. The command must
implement the portable `Request`, `Payload` and `Rpc` traits in addition
to the hosted traits. Match `Rpc::NAME` to `RemoteRequest::MESSAGE_TYPE`
and implement `Payload` for the reply. Put observations in the command.
The device path uses zero for the recorded clock and seed.

A [device outbox](/docs/distributed/transactions) resends the same scope,
sequence and content after losing a reply. The new gateway submits it to
the current primary. The primary returns the last committed reply for
that device, even if a second device used the same gateway and sequence.
Protect that sequence history against rollback and keep one writer per
scope. A device cannot change its own gateway authorization.

## Restore a member

| Situation | Action |
| --- | --- |
| Clean restart or process crash | Call `resume_replica::<Meter>(settings)` using the same identity and journal. |
| All processes stopped | Resume intact journals until a majority can agree on a new view. |
| A disk is lost | Fence the previous process. Use `replace_replica::<Meter>(settings, generation)` on a fresh path with the same identity and a generation above every earlier incarnation. |
| No surviving majority and insufficient intact journals | Restore the missing durable history before accepting new commands. Starting empty copies could lose acknowledged state. |

A replacement stays nonvoting until a live quorum supplies its state. Keep
an external record of the highest generation if disk loss is in scope.
A journal binds the owner, canonical URI, schema, command type, roster and
client permissions. A different certificate, schema or roster needs a
coordinated migration. A renamed file alone cannot change ownership.

The journal syncs a replacement file, renames it over the previous image,
then syncs the parent directory before releasing the step’s votes or
results. Keep the adjacent `.lock` and `.tmp` names reserved. A failed
write stops the replica. Investigate storage, then reopen the verified
journal. Do not treat corruption or a missing file as a new group.

## Keep a counter writable offline

Use this separate module for a grow-only counter. `update` acknowledges
a local journal commit, so a disconnected device can continue collecting
readings. Losing its only copy before synchronization loses those local
increments. A second call to `update(3)` is another increment.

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

Keep the `MergeHandle` alive and use `resume_merge_actor` on restart.
`current()` returns the latest locally committed state. Peers compare
digests and exchange state when it differs. The counter takes the maximum
per member and sums those contributions. Repeated synchronization does
not double-count an increment. Never reset a writer to zero under a
previously used identity.

For a custom `MergeActor`, implement `apply`, `merge` and `valid`. Updates
must advance state in the merge order. Merging must be associative,
commutative and idempotent. Test reorderings, duplicates and partitions
with representative values before using a custom type.

## Plan capacity and test failures

- Ordered actors keep one speculative command at a time. Each serialized
  change, including its proof, can use 8 KiB. State, retained replies and
  pending deliveries share 32 KiB for up to 128 callers, including incoming
  actor routes. Snapshots compact every eight commits. Local-only groups
  restrict submissions to the voters.
- Merge groups support 2 to 128 members and 64 KiB of encoded state.
  One private replication endpoint carries state exchange.
- Keep actor data JSON-compatible, with finite numbers and at most 96 nested
  arrays or objects. Reserve space for receipts when choosing state size.
- The default ordered pulse is 50 ms. A backup starts a view change after
  ten silent pulses. A peer that is slow to persist can also miss that
  deadline. Set `with_pulse` and `with_interval` from measured storage and
  network delays.

The workspace tests simulate message loss, duplicate delivery, partitions,
and restarts with recorded seeds. They also stop real voter processes.
Run them without a separate deployment.

```shell
ACTON_SIMULATION_SEEDS=1024 cargo nextest run --locked -p acton-reactive --features durable --lib durable::simulation
cargo nextest run --locked -p acton-reactive --features durable --test durable_tests --test merge_tests --test transaction_tests
```
