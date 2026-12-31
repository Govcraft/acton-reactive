# API reference (acton-reactive 12.1.0)

Signatures are abbreviated. Private boxed future aliases describe the callback shape. Everything here comes from
`acton_reactive::prelude::*` unless noted.

## Contents

- [Setting up](#setting-up)
- [Building an actor](#building-an-actor)
- [Handlers](#handlers)
- [Lifecycle hooks](#lifecycle-hooks)
- [Sending and asking](#sending-and-asking)
- [Sending later](#sending-later)
- [ActorConfig](#actorconfig)
- [What the prelude exports](#what-the-prelude-exports)

## Setting up

```toml
[dependencies]
acton-reactive = "12"
anyhow = "1" # examples using anyhow::Result
```

The default `catch-handler-panics` catches unwinding handler panics.
Choose additional features explicitly.

| Feature | Provides |
|---|---|
| `ipc`, `ipc-messagepack` | Unix domain sockets, with optional MessagePack support |
| `distributed` | Authenticated nodes and explicit typed exports |
| `ordered`, `crdt` | Replication by majority or local commit and merge, each including `distributed` |
| `durable` | Both replication policies |
| `fleet` | Distributed placement and checkpointed native workers, includes `ordered` |
| `wasm` | Deployable Wasm actors, includes `fleet` |
| `portable` | `acton_core` with `alloc` under `acton_reactive::portable` |
| `distributed,portable` | `DeviceGateway` for device-originated calls and `DeviceLink` for host-originated streams |
| `ordered,portable` | `ReplicaConfig::allow_device` and `DeviceGateway::register_durable` for a device outbox |

Add `serde` with `derive` directly for `#[acton_message(wire)]` or
`#[acton_message(ipc)]`. For embedded `no_std` targets depend directly on
`acton-core` and `acton-executor`. See [portable actors](portable.md).

### Running futures

```rust
use acton_reactive::prelude::*;
use std::time::Duration;

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let task = runtime::spawn(async { 6 * 7 });
    assert_eq!(runtime::time::timeout(Duration::from_secs(2), task).await??, 42);
    app.shutdown_all().await
}
```

Omit `worker_threads` for the default worker pool, or select
`#[acton_main(flavor = "current_thread")]` for one driver. In synchronous
code use `ActonApp::launch()` and `runtime::block_on(app.shutdown_all())`.
Inside an Acton runtime use `ActonApp::launch_async().await`. See
[migration](migration.md) for foreign I/O drivers and concrete types.

## Building an actor

```rust
#[acton_actor]              // requires Default + Debug; both are derived
struct MyState { field: usize }

#[acton_message]            // works on structs and enums
struct MyMessage { data: String }
```

Actor state must implement `Default`, because the actor is constructed with its
default state before handlers are registered. When a field's type has no
`Default` of its own, use `#[acton_actor(no_default)]` and write the impl
yourself:

```rust
use std::io::{stdout, Stdout};

#[acton_actor(no_default)]
struct Printer { out: Stdout }

impl Default for Printer {
    fn default() -> Self { Self { out: stdout() } }
}
```

A managed state needs `Default + Send + Debug + 'static`. Use `Option<T>`
when a peer handle is initially absent, then set
`builder.model.field = Some(...)` before starting. Supply a value with
`runtime::sync::watch::Sender::new(initial)` in a manual `Default` impl
if the model publishes snapshots.

The first three return a `ManagedActor<Idle, State>`, and the last two a
`ManagedActor<Idle, State, Supervising>`:

```rust
app.new_actor::<MyState>()
app.new_actor_with_name::<MyState>("worker".to_string())
app.new_actor_with_config::<MyState>(config)
app.new_supervisor::<MyState>(SupervisionStrategy::OneForOne)
app.new_supervisor_with_config::<MyState>(supervisor_config)
```

Configure handlers on the `Idle` builder, then consume it:

```rust
let handle: ActorHandle = builder.start().await;
```

For one-step construction use `app.spawn_actor::<MyState>(setup).await?`
or `app.spawn_actor_with_setup_fn::<MyState>(config, setup).await?`.
Each setup closure takes the builder by value and returns a boxed, pinned
future that starts it and yields an `ActorHandle`.

```rust
let handle = app.spawn_actor::<MyState>(|mut builder| Box::pin(async move {
    builder.mutate_on_sync::<MyMessage>(|actor, ctx| {
        actor.model.field = ctx.message().data.len();
    });
    builder.start().await
})).await?;
```

For startup subscriptions, call this before consuming the builder.
A running handle can also subscribe to future broadcasts.

```rust
builder.handle().subscribe::<SomeBroadcast>().await;
```

## Handlers

Boxed handler futures require `Send + 'static`, without `Sync`.
Closures and messages keep their existing `Send + Sync` bounds. Await Send-only
I/O directly in `Reply::pending`; `mutate_on` waits for completion before the
next mailbox message. Runtime clones share the root registry, so shutdown from
any clone reaches every registered root.


```rust
pub fn mutate_on<M>(
    &mut self,
    f: impl for<'a> Fn(&'a mut ManagedActor<Started, State>, &'a mut MessageContext<M>) -> FutureBox
        + Send + Sync + 'static,
) -> &mut Self
where M: ActonMessage + Clone + Send + Sync + 'static
```

In practice you write the closure and let inference do the rest:
`|actor, ctx| { ...; Reply::ready() }`. The companions are the same shape:

| Method | Access | Returns |
|---|---|---|
| `mutate_on<M>` | `&mut ManagedActor` | `FutureBox` |
| `act_on<M>` | `&ManagedActor` | `FutureBox` |
| `mutate_on_sync<M>` | `&mut ManagedActor` | nothing; no `.await` allowed |
| `act_on_sync<M>` | `&ManagedActor` | nothing |
| `try_mutate_on<M, T, E>` | `&mut ManagedActor` | boxed future yielding `Result<T, E>` |
| `try_act_on<M, T, E>` | `&ManagedActor` | boxed future yielding `Result<T, E>` |
| `on_error<M, E>` | `&mut ManagedActor` | boxed unit future for handling an error |

Use `Reply::try_ok`, `Reply::try_err` or `Reply::try_pending` in fallible
handlers. Acton discards an `Ok` payload. Send a typed reply explicitly
on every path where an `ask` caller needs an answer.

Inside a handler: `actor.model` is your state, `ctx.message()` is the message,
`ctx.reply_envelope()` is how you answer the sender.

Return `Reply::ready()` for synchronous completion, or
`Reply::pending(async move { ... })` for async work. Clone handles and brokers
*before* the async block; the closure is `Fn`, so it cannot move captured
values out.

Actors of one kind can share a table of handlers and hooks.
Without it each actor builds its own, about a kilobyte for a dozen handlers.

```rust
let counting = Behavior::<Counter>::new(|actor| {   // runs once, on a stand-in
    actor.mutate_on::<Increment>(|actor, _| { actor.model.count += 1; Reply::ready() });
});
let mut counter = app.new_actor::<Counter>();
counter.follow(&counting);      // handlers of its own still win
```

A shared handler reaches what belongs to one actor through `actor.model` or
`actor.handle()`, never through a captured value.

**The ordering guarantee, precisely** (`actor/managed_actor/started/driver.rs`):

- `mutate_on` dispatch is awaited inline in the message loop. The pending
  future completes before the actor takes its next message.
- The actor invokes the `act_on` closure inline and collects its futures
  in `FuturesUnordered`. It polls them together on a flush. The defaults
  are 10 ms or 100 futures. A mutation or graceful shutdown also drains the batch.
  While draining, the actor waits for **all** those futures before receiving
  another message. Avoid waiting for a later message to that actor in any
  of these futures.
- A reply only establishes the effects that preceded sending it. A later
  mutable query can serve as a barrier for earlier awaited handler work.

For independent I/O that must overlap later arrivals, the public
`ActorHandleInterface::tracker()` returns the actor's task tracker. Its
`spawn` method can register work while the actor runs. The work runs on the
actor's own runtime, whichever thread calls `spawn`. For a group of your
own, `TaskTracker::on(handle)` does the same for the runtime you name, and
`runtime()` says which one a group uses. The actor closes its tracker immediately after submitting the main task.
`spawn` still permits adding tasks to a closed group. `try_spawn_on`
requires an open group. `stop()` waits
for them. Never await your own `stop()` or your own tracker's `wait()` in
a handler or tracked task. The tracker does not cancel tasks, supervise
panics or bound concurrency. Give the actor admission control, arrange
cancellation when the actor drops, and report outcomes by message.

### Sharing handlers between many actors

Registering handlers builds a table for one actor.
For thousands of actors of one kind, declare the table once:

```rust
let counting = Behavior::<Counter>::new(|actor| {
    actor.mutate_on::<Increment>(|actor, _| {
        actor.model.count += 1;
        Reply::ready()
    });
});

let mut counter = app.new_actor::<Counter>();
counter.follow(&counting);
```

The closure runs once on a stand-in that never starts. Only its handlers and
lifecycle hooks are kept. Every follower shares the captured values, so keep
what belongs to one actor in its model. A handler registered on the actor
itself wins over the behavior, in either order. A second `follow` replaces
the first.

## Runtime lifetime

Runtime clones share a registry. `actor_count()` counts registered idle
builders and live roots, including separate incarnations with the same
ERN. Dropping an idle builder, stopping it before startup or exiting the
actor task retires its entry. Keeping a completed handle does not retain
the registration. Dropping the last user handle to a live actor does not
stop it. From outside the actor, await `handle.stop().await?` to retire a
temporary root. For a hot loop, compare its setup cost with actor reuse.
`shutdown_all()` shuts down distributed nodes when enabled, attempts a
broker flush, concurrently stops roots within
the system shutdown timeout, then stops the broker. Root failures are logged
and timeout triggers cancellation. A successful return alone does not
confirm every application effect.

## Lifecycle hooks

Lifecycle hooks receive a shared actor reference. Clone handles or copy
state before returning a `Send + 'static` future. For example, register
these on the builder.

```rust
builder.before_start(|_| Reply::ready());
builder.after_start(|_| Reply::ready());
builder.before_stop(|_| Reply::ready());
builder.after_stop(|_| Reply::ready());
```

`start().await` awaits `before_start` and spawns the actor task. That task
awaits `after_start` before receiving messages. A handle can be available
while the hook runs. Use a readiness query when callers need confirmation
and distinguish completion of the hook from success of initialization.
On a graceful stop, `before_stop` precedes closing and draining the inbox.
Forced cancellation can skip it. Cleanup queues unsubscription, attempts
child shutdown and then awaits `after_stop`.

## Sending and asking

From `ActorHandleInterface`:

```rust
fn send(&self, message: impl ActonMessage) -> impl Future<Output = ()>
fn send_sync(&self, message: impl ActonMessage, recipient: &ActorHandle) -> anyhow::Result<()>
fn ask<R: Request>(&self, request: R) -> impl Future<Output = Result<R::Response, AskError>>
fn ask_with_timeout<R: Request>(&self, request: R, timeout: Duration) -> ...
fn stop(&self) -> impl Future<Output = anyhow::Result<()>>
fn id(&self) -> Ern
fn name(&self) -> String
fn children(&self) -> &DashMap<String, ActorHandle>
fn find_child(&self, id: &Ern) -> Option<ActorHandle>
fn reply_address(&self) -> MessageAddress
fn create_envelope(&self, recipient: Option<MessageAddress>) -> OutboundEnvelope
```

Use `handle.send(msg).await` for a one-way notification. It can wait for
mailbox capacity and returns `()` even on delivery failure. The return address
on that envelope is the target handle itself. When actor A needs an answer
from B as another mailbox message, use this inside A's handler.

```rust
let envelope = ctx.new_envelope(&peer.reply_address());
Reply::pending(async move { envelope.send(request).await })
```

B replies via `ctx.reply_envelope()`. Use `envelope.try_send(...).await`
to observe delivery failures. This asynchronous method can wait for
capacity. Success confirms admission only.
`children()` and `find_child()` read a legacy map of adopted children.
It retains stopped children and excludes blueprint registrations.

`ask` requires the message to declare its answer.

```rust
impl Request for GetCount {
    type Response = Count;      // must be ActonMessage + Clone
}
```

The request type determines the caller's result type. A handler can still
send a different message, yielding `AskError::UnexpectedReply` at runtime.

`ask` resolves on the **first** reply, with `DEFAULT_ASK_TIMEOUT` (30s) unless
you use `ask_with_timeout`. The deadline covers the whole exchange including
delivery, because a full inbox makes delivery itself wait.

`AskError` is non-exhaustive. Include a fallback match arm.

| Variant | Means |
|---|---|
| `Undeliverable` | the actor is gone or stopping |
| `NoReply` | all reply addresses were dropped before a response |
| `TimedOut` | deadline elapsed, admitted work can still complete |
| `Cancelled` | cancelled before delivery |
| `UnexpectedReply` | reply had the wrong type |
| `PeerRejected` | the remote peer rejected the request |
| `TransportFailed` | remote transport failed |

A `mutate_on` handler blocks its mailbox until its future returns. A request
to another actor can complete via the private reply channel. Asking yourself
or forming a cycle of waiting actors can stall until timeout. Wrapping the
wait in `Reply::pending` still blocks. Prefer asynchronous reply messages.

`send_sync` schedules a broker request via the current runtime or a shared
fallback. Prefer awaited delivery when order or admission matters.

## Sending later

Inherent on `ActorHandle`, new in 9.1. All three return immediately, having
armed a timer.

```rust
fn send_after(&self, message: impl ActonMessage, delay: Duration) -> ScheduledSend
fn send_at(&self, message: impl ActonMessage, deadline: Instant) -> ScheduledSend
fn send_every(&self, message: impl ActonMessage, interval: Interval, cadence: Cadence)
    -> ScheduledSend
fn with_clock(&self, clock: Arc<dyn Clock>) -> ActorHandle
fn clock(&self) -> Arc<dyn Clock>
```

A `ScheduledSend` ends when the actor does, reports the outcome and runs
on an injectable clock. `send_at` takes a `std::time::Instant`.

`ScheduledSend`:

```rust
fn cancel(&self)                                    // idempotent
fn due_at(&self) -> Option<FireAt>                  // next deadline, None once settled
fn deliveries(&self) -> u64
fn settled(&self) -> Option<ScheduledSendOutcome>   // non-blocking peek
fn is_settled(&self) -> bool
async fn outcome(&self) -> ScheduledSendOutcome     // barrier
async fn wait_for_deliveries(&self, at_least: u64) -> u64
```

Dropping the handle leaves the schedule active. `outcome()` waits for
settlement, so a repeating schedule can wait indefinitely. Use
`wait_for_deliveries(n)` to get the actual count, which can be below
`n` on early settlement. Cancellation cannot recall a send already waiting
for mailbox capacity.

`ScheduledSendOutcome`:

| Variant | Means |
|---|---|
| `Delivered` | reached the inbox; terminal for one-shots only |
| `Cancelled` | cancellation ended the schedule |
| `Abandoned` | the actor's inbox closed first |
| `Undeliverable { detail }` | came due, but the send failed |

### Repeating sends

The first tick lands **one whole interval after the call**, never immediately
(Erlang's `timer:send_interval` convention). `send` first if you also want one
now.

`Interval` requires a nonzero duration.
Build it with `Interval::new(Duration)`, `from_secs`, `from_millis` (all
returning `Option`) or `Duration::try_into()`, which yields `ZeroInterval`.

`Cadence` picks how the gap is measured:

| Variant | Next deadline | Use for |
|---|---|---|
| `FixedRate` | `armed_at + n * interval` on a fixed grid | ticks that mark *times* |
| `FixedDelay` | `now_after_send + interval` | ticks that mark *gaps* |

**Missed ticks are skipped and coalesced.** If a schedule falls behind, the
deadlines that went by are stepped over rather than fired as a burst; at most
one tick is ever pending. So advancing a clock by three intervals delivers
**one** message, not three, under either cadence.

A repeating schedule remains active until cancellation, actor stop or
delivery failure. Dropping the returned handle leaves it running.

### Testing scheduled sends

Use `ManualClock` for sends on the returned handle. This does not advance
unrelated runtime timers or the local `ask` deadline.

```rust
use std::{sync::Arc, time::Duration};

let clock = Arc::new(ManualClock::new());
let scheduled = handle.with_clock(clock.clone()).send_after(Tick, Duration::from_secs(60));

assert_eq!(clock.armed(), 1);          // armed before `send_after` returned
clock.advance(Duration::from_secs(60));
assert_eq!(scheduled.outcome().await, ScheduledSendOutcome::Delivered);
```

`Clock` is a two-method trait: `now()` and `timer(deadline) -> Timer`. `timer`
registers the deadline synchronously before returning, so
a test that arms a schedule and immediately advances the clock is not racing
the timer task's first poll. `ManualClock::armed()` is exact for the same
reason. `ManualClock` also has `starting_at`, `advance`, and `advance_to`,
which never moves time backwards.

## ActorConfig

```rust
ActorConfig::new(id: Ern, broker: Option<BrokerRef>) -> Self
ActorConfig::new_with_name(name: impl Into<String>) -> anyhow::Result<Self>
ActorConfig::for_supervised_child(name, parent: ParentRef, broker: Option<BrokerRef>) -> anyhow::Result<Self>
```

`new` takes **two** arguments. The 8.x three-argument form
`ActorConfig::new(id, Some(parent), broker)` no longer exists.

`for_supervised_child` enforces `limits.max_supervision_depth` from
`config.toml`, by default `MAX_SUPERVISION_DEPTH` (10), and returns an error
rather than building an over-deep identifier.

Const builders, all chainable:

```rust
.with_inbox_capacity(usize)
.with_turn_budget(TurnBudget)
.with_restart_policy(RestartPolicy)
.with_supervision_strategy(SupervisionStrategy) // gives a SupervisorConfig
.with_escalation(Escalation)                    // only on a SupervisorConfig
.with_restart_limiter(RestartLimiterConfig)
```

`TurnBudget::new(32)` returns `Some` for a positive value. The
default budget is 64 turns. A yield lets other ready tasks run. It
cannot preempt a running handler or force a batch of futures to finish.

`RestartLimiterConfig` has an `enabled: bool` field alongside the counts, so
build it with `..Default::default()` rather than listing fields.

## What the prelude exports

Macros from `acton_macro`, all of `acton_ern`, `async_trait`,
`runtime` and `TurnBudget`. Import `#[acton_test]` separately with
`use acton_test::prelude::acton_test;`.

**Core:** `ActonApp`, `ActorRuntime`, `ActorHandle`, `Broker`, `BrokerRef`,
`ParentRef`, `Reply`, `AskError`, `DEFAULT_ASK_TIMEOUT`, `ScheduledSend`,
`ScheduledSendOutcome`, `Cadence`, `Interval`, `ZeroInterval`, `FireAt`, `Clock`,
`SystemClock`, `ManualClock`, `Timer`.

**Actors and supervision:** `ActorConfig`, `SupervisorConfig`,
`SupervisorHandle`, `ActorRole`, `Plain`, `Supervising`, `ManagedActor`, `Behavior`, `Idle`,
`Started`, `SupervisedChild`, `SupervisionState`, `SupervisionStatus`,
`SupervisionStrategy`, `SupervisionDecision`, `SupervisionError`,
`SupervisionEscalated`, `RestartPolicy`, `RestartLimiter`,
`RestartLimiterConfig`, `RestartStats`, `RestartGeneration`,
`RestartLimitExceeded`, `BackoffDelay`, `ChildIndex`, `ChildRestarted`,
`ChildSupervised`, `Escalation`, `TerminationReason`, `MAX_SUPERVISION_DEPTH`.

**Messages:** `ActonMessage`, `MessageAddress`, `OutboundEnvelope`,
`SystemSignal`, `BrokerRequest`, `BrokerRequestEnvelope`, `ChildTerminated`,
`FlushBroadcasts`, `BroadcastsFlushed`.

**Traits:** `ActorHandleInterface`, `Broadcaster`, `Request`, `Subscribable`,
`Subscriber`.

**Under `ipc`:** `IpcClient`, `IpcClientConfig`, `IpcConfig`, `IpcEnvelope`,
`IpcError`, `IpcListenerHandle`, `IpcListenerStats`, `IpcResponse`,
`IpcTypeRegistry`, `RemoteActorRef`, `ShutdownResult`.

**Under `ipc` or `distributed`** the prelude exports `RemoteRequest`.
Import network types from `acton_reactive::distributed` and replicated
state types from `acton_reactive::durable`. Use `acton_reactive::fleet`
for [placement and Wasm](placement.md). Ordered client queues and
outgoing commands use [transactional delivery](transactions.md).
