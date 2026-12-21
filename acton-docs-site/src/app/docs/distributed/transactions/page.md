---
title: Transactional delivery
nextjs:
  metadata:
    title: Transactional delivery
    description: Persist a command before contact, recover its reply and commit outgoing messages with ordered actor state.
---

A disconnected client can persist a request before sending it. An ordered
actor can commit its reply, state and outgoing messages as one replicated
change. These are two different recovery points. Choose the one that
matches where work enters your system.

```toml
[dependencies]
{% $dep.ordered %}
serde = { version = "1", features = ["derive"] }
anyhow = "1"
```

## Keep a command across a client restart

The following functions use the `Meter`, `Add` and imports from
[Durable actors](/docs/distributed/durable-actors). Give this client its
own identity and a private journal path. A queue owns the full sequence of
commands from that identity to that destination, starting at one.

```rust
use acton_reactive::durable::{DurableClient, DurableInbox};

async fn queue_first(
    client: &DurableClient<Meter>,
    path: PathBuf,
) -> anyhow::Result<()> {
    let mut inbox = client.create_inbox(path).await?;
    let command = DurableRequest::new(1, Add(17))
        .with_input(RecordedInput { tick: 100, seed: 7 });
    inbox.enqueue(&command).await?;
    Ok(())
}

async fn resume_first(
    client: &DurableClient<Meter>,
    path: PathBuf,
) -> anyhow::Result<()> {
    let mut inbox: DurableInbox<Meter> = client.resume_inbox(path).await?;
    if let Some((sequence, (total, tick))) =
        inbox.next(Duration::from_secs(10)).await?
    {
        println!("Command {sequence} committed {total} at {tick}");
        inbox.acknowledge(sequence).await?;
    }
    Ok(())
}
```

`enqueue` writes locally. `next` drives delivery of the oldest entry and
saves its reply. A crash after printing but before `acknowledge` can print
the same reply again. Use a stable key for any external effect. If the
effect is charging a card, keep the same payment ID through every retry.

| Event | Recovery |
| --- | --- |
| No reachable majority | Leave the entry queued and call `next` again after reconnecting. |
| Reply persisted locally | `next` can return it even when all voters are down. |
| Client lost its acknowledgement confirmation | Repeat `acknowledge` for the last consumed sequence. |
| Local storage error | Investigate the error and reopen the same journal with `resume_inbox`. |
| Queue full | Drain pending replies before adding more work. |

`status().await?` reports `acknowledged`, `pending` and `ready`. Only one
writer may open the journal. Keep the same binding and avoid issuing direct
commands from the same client alongside this queue.

## Keep a command across a device restart

Firmware can use `acton_core::routing::DurableRef` without a heap or a
filesystem. Pair it with an [ordered device grant](/docs/distributed/durable-actors).
Run this test from the Acton workspace to drop a committed reply and
replace both the gateway and primary.

```shell
cargo nextest run --locked -p acton-reactive --features ordered,portable --test device_durable_tests
```

1. Reserve two independent erase banks for the outbox. Implement
   `storage::Flash`, including ordered durability barriers. Size each bank
   with `Outbox::<F, N, CAP>::required_bank_size()`. `RamFlash` simulates
   the driver in volatile memory.
2. Call `DurableRef::<R, _, N, CAP>::create(flash, scope, uri)?` once on
   erased banks. Persist a mutation with `enqueue(&request)?` even when
   offline. Use `enqueue_at(sequence, &request)?` if rebooting before
   seeing the returned sequence is possible.
3. On reboot use `resume` with the original partition, scope and URI.
   Call `deliver(&client).await?` for the oldest queued command. It saves
   the answer before returning a receipt. `saved()?` can read it offline.
4. Record local consumption by scope and sequence, then call
   `acknowledge(receipt.sequence)?`. The next command can now proceed.
   A crash before acknowledgement can expose the receipt again.

`N` bounds the number of commands. Choose `CAP` large enough for the
largest of the encoded reply, the encoded command plus 24 bytes, and the
encoded command plus three bytes plus the URI and operation name. Set
both client and gateway `MAX` to fit the reply and the command with its
24-byte header. Test full queues and interrupted writes on the target.

Ordinary gateway registrations reject queued delivery. With
`register_queued` a custom handler must persist its own command and
result atomically by scope and sequence. Use `register_durable` for the
ordered actor implementation. Neither method makes external effects
atomic with actor state.

## Commit outgoing work with state

Suppose a collector records each increment and forwards it to a separate
meter. The collector's `emit` method sees the proposed state and reply.
It constructs a typed outgoing command without performing network I/O.
Keep this method deterministic for the same reason as `apply`. Replay can
invoke either method multiple times.

```rust
use acton_reactive::{distributed::DeliveryError, durable::Outbox};

#[derive(Default, Serialize, Deserialize)]
struct Collector(Meter);

impl DurableActor for Collector {
    const SCHEMA: &'static str = "example.collector.v1";
    type Command = Add;
    type Reply = (u64, u64);

    fn apply(&mut self, command: Add, input: RecordedInput) -> Self::Reply {
        self.0.apply(command, input)
    }

    fn emit(
        &self,
        command: &Add,
        input: RecordedInput,
        _reply: &Self::Reply,
        outbox: &mut Outbox<'_>,
    ) -> Result<(), DeliveryError> {
        outbox.send::<Meter>("meter", command, input)
    }
}

fn routes(
    collector: &AgentUri,
    meter: &AgentUri,
    voters: [PeerId; 3],
    caller: PeerId,
    directory: PathBuf,
) -> std::io::Result<(ReplicaConfig, ReplicaConfig)> {
    let source = ReplicaConfig::new(collector.clone(), voters, directory.join("source"))
        .allow(caller)
        .send_to::<Meter>("meter", meter, voters)?;
    let target = ReplicaConfig::new(meter.clone(), voters, directory.join("meter"))
        .receive_from::<Collector>(collector, voters)?;
    Ok((source, target))
}
```

On each voter, call `routes` with that voter's private directory and the same
two addresses, voter list and caller. Pass the resulting configurations to
`create_replica::<Collector>` and `create_replica::<Meter>`. Retain both
handles. A destination may use a different voter set. Use the destination
roster in `send_to` and the source roster in `receive_from`. Configure
authenticated connections between the groups. Route bindings belong to
the journal identity.

An invalid route or a full outbox rejects the proposed change. Once the
source commits, it can reply while the destination is still down. The
primary retries the oldest pending message per destination. A destination
records its receipt with its own state so a lost acknowledgement can be
retried. The source then commits a confirmation before removing the item.

**The two actors commit separately.** A source reply confirms the intent to
deliver. Observe `status().pending_deliveries` to follow progress or model a
separate confirmation in your application when the destination must respond.

## Budget space for queued work

- A client inbox holds up to 64 entries, including a reply awaiting acknowledgement.
- An actor can retain up to 64 outgoing messages across at most 16 destinations.
  There is no ordering guarantee between different destinations.
- An encoded queued request must fit in 7,680 bytes including its envelope.
  State, receipts and pending work share a 32 KiB model budget. An individual
  change must fit in 8 KiB. Large payloads can exhaust these budgets first.

Run the outage, duplicate, failover and cold restart cases from the repository root.

```shell
cargo nextest run --locked -p acton-reactive --features ordered --test transaction_tests
```
