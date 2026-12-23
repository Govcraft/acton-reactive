# Recover requests and outgoing messages in Acton 12

Use `ordered` on Unix. Read [ordered actors](durability.md) for wire
types, journal ownership and retry identity. A client inbox protects work
before a majority sees it. An actor outbox protects work created by a
replicated transition. A client and an actor can use both.

## Persist requests before sending

Give each `DurableClient<A>` queue one private path and exclusive use of
that caller identity for this destination. Start its sequence at one.
Never interleave direct commands under the same caller identity.

1. Create the queue with `client.create_inbox(path).await?`. Reopen with
   `client.resume_inbox(path).await?` after restarting.
2. Build a `DurableRequest::new(sequence, command).with_input(input)`.
   Await `inbox.enqueue(&request).await?` to persist it locally.
3. Await `inbox.next(timeout).await?` to drive the oldest request and
   save its response. A locally saved reply can be returned with all
   voters offline. An empty queue returns `None`.
4. Consume `Some((sequence, reply))`. After making the result durable
   downstream, call `inbox.acknowledge(sequence).await?`. Repeating the
   latest acknowledgement is safe. A crash before acknowledgement can
   repeat the external effect, so use an idempotency key at that boundary.

Check `inbox.status().await?` for `acknowledged`, `pending` and `ready`.
When the majority is unreachable, leave the request queued. Resolve
storage errors before resuming the same file. Allow 64 pending entries,
including a reply waiting for acknowledgement.

## Queue a command on a device

Use `acton_core::routing::DurableRef<R, F, N, CAP>` with one writer per
16-byte `Scope`. The flash driver must expose two independent erase banks
and ordered sync barriers. Size each bank using
`Outbox::<F, N, CAP>::required_bank_size()`. Choose `CAP` to fit the
reply, the request with its 24-byte delivery header, and the request
with its URI, operation name and three length bytes. Set `MAX` on the
client and gateway to fit the delivery header plus request and the reply.

1. Use `create` on erased banks. Use `resume` with the original scope and
   address after reset. Store the command with `enqueue` before sending it.
   For an uncertain enqueue, repeat `enqueue_at` with its exact sequence.
2. On all voters enable `ordered,portable` and configure
   `allow_device(scope, gateways)?` before creating the journal. Each
   scope occupies one of 128 ordered caller slots. Gateways are trusted
   to act on behalf of that device. Bind each authenticated channel to
   its authorized scope with `register_durable(client, scope, timeout)?`.
   An ordinary `allow` grant does not give that permission.
3. Call `deliver(&client).await?`. A committed reply can be recovered after
   a gateway and primary change. Read a saved reply offline with `saved`.
   Persist local consumption before `acknowledge(receipt.sequence)?`.
   Treat external effects as independently recoverable operations.

Use `register_queued` only if the application atomically stores commands
and replies and enforces sequence, identity and content itself. For a
replaceable device checkpoint use `storage::Journal` on its own two banks.
`RamFlash` simulates flash in volatile memory.

## Commit an outgoing command with the state

Define a stable route such as `"meter"` on the source replica configuration
with `send_to::<Meter>("meter", &meter_uri, meter_voters)?`. At the receiver,
use `receive_from::<Collector>(&collector_uri, collector_voters)?`. Use the
opposite group's voter set at each end. The bindings are part of journal
identity. Connect the groups with authenticated sessions.

For a `Collector` whose command is also the meter's command, implement this
method inside `impl DurableActor for Collector`. Import `Outbox` and
`RecordedInput` from `durable` and `DeliveryError` from `distributed`.

```rust
fn emit(
    &self,
    command: &Self::Command,
    input: RecordedInput,
    _reply: &Self::Reply,
    outbox: &mut Outbox<'_>,
) -> Result<(), DeliveryError> {
    outbox.send::<Meter>("meter", command, input)
}
```

`emit` sees the proposed state and reply. Keep it deterministic and free
of I/O, like `apply`. A missing route or full outbox rejects the change.
A successful source reply confirms the state, reply and intent to deliver.
The destination commits separately. The primary retries in order per
destination. The destination commits a receipt with its state, so a lost
acknowledgement can be retried. Source confirmation retires the pending
item. Use `status().pending_deliveries` to observe progress.

Budget 64 messages across at most 16 destinations. Queued requests,
including their envelope, must fit in 7,680 bytes. The model has 32 KiB
for state, receipts and pending work, and one change must fit in 8 KiB.
Test a lost acknowledgement, offline destination, primary change and a
restart with a reply waiting for local acknowledgement.

```sh
cargo nextest run --locked -p acton-reactive --features ordered --test transaction_tests
```
