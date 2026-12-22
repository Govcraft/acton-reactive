---
name: acton-reactive
description: Design, review, migrate and test Rust actor systems with Acton Reactive 11. Use for state ownership, message ordering, Acton futures and timers, supervision, Unix IPC, authenticated agent-URI routing, replicated state, durable inboxes and outboxes, offline merges, distributed supervision, Wasm deployments, device-initiated calls, flash outboxes and no_std actors.
---

# Writing Acton Reactive applications

Give each changing piece of state an owner. Send that owner commands,
let it decide the next step, and make completion observable. Use Part 1
for design and review, and Part 4 for a runnable managed actor.

Target **acton-reactive 11.1.0**. Check the application's lockfile,
target and enabled features before suggesting an API. A managed actor runs
on the Acton scheduler and needs `std`. For firmware, start with
[portable actors](references/portable.md). For an upgrade, read
[migration](references/migration.md).

## Part 1: The four reflexes to unlearn

Use these checks when reviewing managed actors. A small working example
can miss ordering and shutdown failures that occur under load.

### Reflex 1: reaching for `Arc<Mutex<T>>`

When several tasks write the same map, decide who owns the
check-and-update operation. The actor runs one `mutate_on` handler at
a time. Put the map in its model. Let workers ask the actor for a
decision or tell it about a change. A lock held across an `await` can
delay other users of the lock and every queued message.

```rust
// Fragment from an inventory actor with application-defined Sku and Restock.
#[acton_actor]
struct Inventory {
    stock: HashMap<Sku, u32>,
}

let mut inventory = app.new_actor::<Inventory>();
inventory.mutate_on::<Restock>(|actor, ctx| {
    *actor.model.stock.entry(ctx.message().sku.clone()).or_default() += ctx.message().qty;
    Reply::ready()
});
```

An immutable `Arc<Config>` shared for reading and an `Arc<AtomicU64>`
used for diagnostics can be appropriate. Look for multiple writers
making decisions from shared mutable state.

### Reflex 2: writing the orchestrator in `main`

Look for a sequence of sends that keeps track of outstanding decisions.
For a service handling many orders, this loop can serialize independent
requests.

```rust
// A sequential call chain for a single order.
let order = orders.ask(GetOrder { id }).await?;
if order.needs_review {
    let verdict = reviewer.ask(Review { order: order.clone() }).await?;
    if verdict.approved {
        shipping.send(Ship { order }).await;
    }
}
```

The active step, completed decisions and outstanding replies are
workflow state. Put them in a coordinator when you need concurrent
orders, supervision or progress queries. The actor remembers which orders await a
decision and handles results as messages. In this fragment the builder
wires both peers before startup. Handle admission failures and timeouts as
explicit workflow outcomes in a service.

```rust
#[acton_actor]
struct Fulfillment {
    awaiting_review: HashMap<OrderId, Order>,
    reviewer: Option<ActorHandle>,
    shipping: Option<ActorHandle>,
}

fulfillment.mutate_on::<OrderPlaced>(|actor, ctx| {
    let order = ctx.message().order.clone();
    if order.needs_review {
        let reviewer = actor.model.reviewer.as_ref().expect("reviewer wired");
        let out = ctx.new_envelope(&reviewer.reply_address());
        actor.model.awaiting_review.insert(order.id.clone(), order.clone());
        Reply::pending(async move { out.send(Review { order }).await })
    } else {
        let shipping = actor.model.shipping.clone().expect("shipping wired");
        Reply::pending(async move { shipping.send(Ship { order }).await })
    }
});

fulfillment.mutate_on::<ReviewCompleted>(|actor, ctx| {
    let verdict = ctx.message();
    let Some(order) = actor.model.awaiting_review.remove(&verdict.id) else {
        return Reply::ready();
    };
    if !verdict.approved {
        return Reply::ready();
    }
    let shipping = actor.model.shipping.clone().expect("shipping wired");
    Reply::pending(async move { shipping.send(Ship { order }).await })
});
```

The reviewer sends its result through `ctx.reply_envelope()`. A plain
`reviewer.send(...)` uses the reviewer's own return address, so it would
receive its own reply. Use `ctx.new_envelope(...)` when the current actor
needs to handle the answer as another message.

Use `main` for wiring, startup and shutdown. At a real process boundary
such as a terminal, socket or HTTP response, choose how to get results out.

| Need | Use |
|---|---|
| One answer now | `handle.ask(req).await?` |
| Latest snapshot, intermediate changes may be skipped | `runtime::sync::watch` |
| Every event while connected | A bounded `runtime::mpsc` per consumer with awaited sends and explicit closure handling |
| Another process on the same Unix host | [IPC requests or subscriptions](references/ipc.md) |
| A peer on another host | [An explicit authenticated export](references/distributed.md) |

A snapshot channel leaves the actor in charge of decisions. Acton's
`watch::Sender<T>` needs an initial value. Provide it in a manual
`Default` implementation, then subscribe via the builder before startup.
For `T: Clone`, `send_replace` updates even without receivers. `send`
fails without receivers and leaves the previous value in place.

```rust
use acton_reactive::prelude::*;
use runtime::sync::watch;

#[acton_actor(no_default)]
struct Progress {
    updates: watch::Sender<u64>,
}

impl Default for Progress {
    fn default() -> Self {
        Self { updates: watch::Sender::new(0) }
    }
}
```

`subscribe()` treats the current revision as seen. Read it with
`borrow()` and await `changed()` for later revisions. Choose a separate
acknowledgment or durable protocol if an event must survive a disconnect.

### Reflex 3: spawning untracked work in a handler

An untracked task can outlive the actor, evade mailbox backpressure and
fail without triggering supervision. Prefer `Reply::pending` for work that
may hold the mailbox while it finishes. Handler futures require `Send + 'static`.

When a long-lived operation must overlap *later* arrivals, a read-only
handler can still block the next batch. Give stateful work its own actor.
For independent I/O, `actor.handle().tracker().spawn(...)` can attach work
to the actor's stop barrier. Keep decisions in the actor, send outcomes
back as messages, and provide cancellation and admission control. Tracking
alone provides neither a concurrency limit nor panic supervision.
See [the handler details](references/api.md#handlers).

For actor timers, use `handle.send_after(msg, delay)`, `send_at` or
`send_every`. They return a `ScheduledSend`. Call `cancel()` explicitly
when the schedule should end early. Dropping the handle leaves it active.
Use `with_clock` and a `ManualClock` to test deadlines deterministically.

### Reflex 4: treating `ask` as a function call

Before calling `ask`, check which mailbox must make progress before
the caller can receive its reply. It works well in `main`, tests or an
HTTP handler that needs one answer.

**Prefer send-and-react inside the system.** A mutable handler waits inline,
including inside `Reply::pending`. A request to an independent actor can succeed,
but blocks progress on the caller. Self-asks and cyclic waits can time out.
Read-only futures can also stall the next mutation when the runtime drains them.
Use the reply envelope and handle results as messages when progress depends on
another mailbox turn.

---

## Part 2: Decomposing a problem into actors

1. **List the state that changes.** Each
   distinct piece of mutable state that has its own lifetime is a candidate
   actor.
2. **Give each piece exactly one owner.** That owner is an actor. The state
   becomes its `#[acton_actor]` struct fields, reached as `actor.model`.
3. **List what crosses between owners.** Each of those is a message, a
   `#[acton_message]` struct. Name them as facts or requests
   such as `OrderPlaced` or `Restock`.
4. **Choose a reply path.**
   - Caller is outside the system → `Request` + `ask`.
   - Caller is another actor → use `ctx.new_envelope(&peer.reply_address())` and handle the reply as a message.
   - Many listeners care → broadcast through the broker.
5. **Decide what happens when a piece fails.** If it should come back, it is a
   supervised child with a blueprint (see `references/supervision.md`). Do not
   start a second restart loop around the engine.
6. **Decide what an operator will want to change without recompiling.**
   Acton reads runtime timeouts and limits from `acton/config.toml`.
   Configure logging in the application. Check the active platform's lookup
   paths and supply complete nested tables as described in
   [configuration.md](references/configuration.md).

Consider an actor for a function that coordinates peers and needs to
remember progress between calls.

Use a function for pure computation, an `Arc` for shared immutable data
or an atomic for a diagnostic counter. A managed actor costs a task and a
mailbox. Give it responsibility for decisions that need a consistent view
of the state.

---

## Part 3: Choosing a handler

Choose by state access and ordering. In 11.1.0 both kinds of handler
run their closure on the actor's mailbox loop.

| | `mutate_on<M>` | `act_on<M>` |
|---|---|---|
| Access to `model` | `&mut` | `&` (read-only) |
| Ordering | strictly sequential | futures overlap within a batch |
| `Reply::pending` future | awaited inline | polled when the batch drains |
| Use for | changing state, ordered effects | independent reads and forwarding |

The runtime drains the batch on the flush timer, at the high-water mark,
before a mutation, and during graceful shutdown. It waits for the whole batch before
reading the inbox again. A slow read can delay **any** later message.
Never wait on a future that needs another turn of this mailbox. A reply
proves only what happened before the reply was sent.

Fallible variants `try_mutate_on<M, T, E>` and `try_act_on<M, T, E>` pair with
`on_error<M, E>` for centralised error handling. Sync variants
`mutate_on_sync` / `act_on_sync` exist for handlers with no `.await` at all.

Return `Reply::ready()` when the handler is done, `Reply::pending(fut)` when it
has async work. Clone any handle or broker you need *before* the async block.

---

## Part 4: A managed actor in v11

This example needs `acton-reactive` 11 and `anyhow` 1. Import
`acton_reactive::prelude::*` and use `#[acton_main]` to drive futures
and managed actors. The prelude includes `runtime`. See
[the API reference](references/api.md) for additional signatures.

```rust
use acton_reactive::prelude::*;

#[acton_actor]                       // state, must be Default + Debug
struct Counter { count: u64 }

#[acton_message]                     // message, also works on enums
struct Increment;

#[acton_message]
struct GetCount;

#[acton_message]
struct Count { value: u64 }

impl Request for GetCount {          // makes GetCount usable with `ask`
    type Response = Count;
}

#[acton_main]
async fn main() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;

    let mut counter = app.new_actor::<Counter>();
    counter.mutate_on::<Increment>(|actor, _| {
        actor.model.count += 1;
        Reply::ready()
    });
    counter.act_on::<GetCount>(|actor, ctx| {
        let reply = ctx.reply_envelope();
        let value = actor.model.count;
        Reply::pending(async move { reply.send(Count { value }).await })
    });
    let handle = counter.start().await;

    handle.send(Increment).await;
    let count = handle.ask(GetCount).await?;   // resolves on the first reply
    assert_eq!(count.value, 1);

    app.shutdown_all().await
}
```

**Choose the barrier for the effect.** A query handled by `mutate_on` runs
after preceding handlers and their awaited futures in the same mailbox.
An `act_on` query can overlap earlier read-only work. Neither proves another
actor processed a message or that a detached task finished.

### Common operations

| Need | Reach for |
|---|---|
| Fire and forget | `handle.send(msg).await` |
| Send it later | `handle.send_after(msg, delay)` / `send_at(msg, deadline)` |
| Send it repeatedly | `handle.send_every(msg, interval, Cadence::FixedRate)` |
| Drive scheduled time in a test | `handle.with_clock(Arc::new(ManualClock::new()))` |
| Ask and wait for one reply | `handle.ask(req).await?` (needs `impl Request`) |
| Ask with a deadline | `handle.ask_with_timeout(req, dur).await?` |
| Reply from a handler | `ctx.reply_envelope()` then `.send(reply).await` |
| Tell many listeners | `broker.broadcast(msg).await` |
| Receive initial broadcasts | Subscribe before producers publish, usually on the builder |
| Wait for prior local broker fan-out | `broker.ask(FlushBroadcasts).await` |
| A supervisor (after 11.1) | `app.new_supervisor::<T>(SupervisionStrategy::OneForOne)` |
| A child that restarts on failure | `supervisor.supervise_with(&runtime, config, \|a\| { .. }).await?` |
| Stop everything | `app.shutdown_all().await?` |

**Lifecycle and delivery in v11**

- A running handle can subscribe. Earlier broadcasts are never replayed.
- `unsupervise` now **stops** the child. Use `release` to detach and keep it
  running. This changed in 9.0 and the compiler will not tell you.
- An `ActorHandle` names one incarnation and goes stale across a restart,
  so handle delivery failures. Hold a `SupervisedChild` and check `.current()` for a snapshot.
  Use `wait_generation` when you must observe a replacement.
- `start().await` can return before `after_start` completes. The actor awaits
  the hook before processing its first message. Waiting in the hook for a
  message to the same actor prevents that message from running.
- Local `ask_with_timeout` includes mailbox admission. IPC
  `request_with_timeout` starts its timer after writer queue admission.
  See `references/ipc.md` for deadlines and push delivery.

---

## Part 5: Crossing process and device boundaries

- A local actor uses an `Ern`. A network service publishes an explicit
  `agent://` URI. Pin both peer identities, authorize the caller on the
  export, and register each wire type. A normal remote send confirms
  admission. A lost reply can leave the result unknown.
- Choose `ordered` when concurrent writers must agree before a change
  succeeds. Use a fixed odd group of at least three voters. Reuse the same
  client identity, sequence, command and recorded input on a retry.
- Choose `crdt` when nodes need to update offline and states can merge
  associatively, commutatively and idempotently. A successful update
  acknowledges the local journal. `durable` enables both policies.
- For a queued command across client restarts or delivery between two
  ordered actors, see [transactional delivery](references/transactions.md).
  Distinguish the local write, majority commit and destination receipt.
- Choose [placement](references/placement.md) with `fleet` for a managed
  actor that can move between eligible hosts. Use a native factory and a
  checkpoint, or enable `wasm` to deploy code with portable state.
- Keep clocks, random samples and external effects outside replayed
  transitions. Built-in disk journals require Unix. Supervision alone
  reconstructs actors from a blueprint and cannot restore application state.
- On a constrained device, choose a bounded `acton-core` mailbox and the
  standalone `acton-executor` scheduler. A host gateway can connect a
  trusted device stream to an authenticated export. Use `acton-core`
  with `secure-link` for authenticated device datagrams.
- Inside a WebAssembly module, managed actors share one thread. On
  `wasm32-wasip1` the caller of `#[acton_main]` or `runtime::block_on`
  polls them. In a browser or Node, enable `web` and start the entry
  point with `acton_web::spawn`, because `block_on` cannot wait there.
  A panic aborts the whole module on both targets, so return errors from
  `try_*` handlers. `ipc` and `distributed` do not build for either.
- In 11.1, use [`routing::ActorRef`](references/portable.md) to ask a
  local actor or an authorized host through one typed interface. For a
  mutation that must survive a lost reply, pair `DurableRef` with an
  [ordered device grant](references/transactions.md). Preserve its scope
  and sequence when the gateway or primary changes.

## Part 6: Before you say it is done

Start with these checks and run the feature combinations used by the application.

```sh
rg 'Arc<(Mutex|RwLock)' --type rust     # every hit needs a reason
rg 'spawn(_blocking)?\(' --type rust    # check ownership, bounds and cancellation
rg 'sleep\(' --type rust                # none as synchronisation, none as a timer
cargo clippy --all-targets -- -D warnings
cargo nextest run
```

Then read it once against these questions:

- Does every piece of mutable state have exactly one owning actor?
- Is `main` only wiring and shutdown, with no workflow logic?
- Is every handler chosen by state access rather than by desired concurrency?
- Can a handler wait for its own mailbox, directly or through another actor?
- Do tests wait for the actual effect with a query, event or generation? Would each test
  actually fail if the behaviour it names were broken?
- Does each temporary root reach `stop().await` or exit on its own? Dropping
  a running handle alone leaves the actor alive. A dropped idle builder
  and a completed root both leave the shared runtime registry.
- Does shutdown end active I/O and release outstanding callers? Are the
  documented tuning keys actually read by the runtime version in use?

---

## Reference files

Read the references relevant to the task.

| Need | File |
|---|---|
| Exact signatures, prelude contents, error types | `references/api.md` |
| Supervision, restart policies, blueprints, escalation | `references/supervision.md` |
| Deterministic tests, barriers, no sleeps | `references/testing.md` |
| What belongs in `config.toml`, where it lives, every key | `references/configuration.md` |
| Broker, broadcast ordering, flush | `references/pubsub.md` |
| Cross-process actors over Unix sockets (`ipc` feature) | `references/ipc.md` |
| Network identity, URI exports, typed calls and deadlines | `references/distributed.md` |
| Ordered replication, replay, failover and offline merging | `references/durability.md` |
| Client journals and replicated outgoing messages | `references/transactions.md` |
| Distributed supervision, native checkpoints and Wasm | `references/placement.md` |
| `no_std` scheduling, typed mailboxes and device links | `references/portable.md` |
| Upgrading from 8.x, 9.x or 10.x | `references/migration.md` |

When ordering or failure handling matters, follow the matching source
and regression tests. In the workspace start with
`acton-reactive/src/actor/managed_actor/started/driver.rs` for the loop,
`actor/supervision/` for restarts, `distributed/` for peer messaging,
`durable/` for replicated state, `distributed/fleet/` for placement and `acton-executor/src/`
for scheduling.
