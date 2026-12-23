---
title: Migration Guide
nextjs:
  metadata:
    title: Migration Guide
    description: Upgrading Acton Reactive, and coming to it from other actor frameworks.
---

Two kinds of migration live here: [upgrading between Acton versions](#upgrading-acton-reactive), and mapping concepts from another actor framework onto Acton.

## Upgrading Acton Reactive

### 11.x → 12.0.0

Run `cargo add acton-reactive@12` and `cargo add --dev acton_test@12`. The
compiler finds the changes below, except that a supervisor which
[stops itself](#a-supervisor-that-stops-itself-starts-again) may now start
again.

An `ActorHandle` is now one pointer that all of its clones share, so its
two public fields are gone.

| Previously | Now |
|---|---|
| `handle.broker.as_ref()` | `handle.broker()` |
| `(*handle.broker).clone()` | `handle.get_broker()` |
| `handle.parent` | `actor.parent()` on the `ManagedActor` |

The runtime never set `parent` on a handle, so code that read it always
saw `None`. An `Arc<ActorHandle>` still works and no longer saves
anything over a plain `ActorHandle`.

`ActorConfig::with_restart_limiter` takes a `RestartLimiterConfig` or an
`Arc` of one, so that many children can share it. Existing calls compile
unchanged, except in a `const` context.

#### A supervisor names its strategy

Only an actor made with a strategy can restart its children, and the
compiler checks it. `SupervisionStrategy` no longer has a default, so a
supervisor that never chose one stops compiling. It used to run as
`OneForOne` without saying so.

| Previously | Now |
|---|---|
| `runtime.new_actor::<Pool>()`, then `supervise_with` | `runtime.new_supervisor::<Pool>(SupervisionStrategy::OneForOne)` |
| `runtime.new_actor_with_config::<Pool>(config.with_supervision_strategy(s))` | `runtime.new_supervisor_with_config::<Pool>(config.with_supervision_strategy(s))` |
| `config.with_escalation(e)` | `config.with_supervision_strategy(s).with_escalation(e)` |
| `handle.supervise(child)` | `handle.start_child(child)` |
| `supervise_with::<Worker>(..)` | `supervise_with::<Worker, _>(..)` |
| `supervise_deferred::<Worker>(..)` | `supervise_deferred::<Worker, _>(..)` |
| `SupervisionStrategy::default()` | name the strategy |

Types you wrote out for a supervisor change with it. Its configuration is a
`SupervisorConfig`, its handle a `SupervisorHandle`, its builder a
`ManagedActor<Idle, Pool, Supervising>`, and a child that supervises is a
`SupervisedChild<Supervising>`, whose `current()` and `wait_running()` return
`SupervisorHandle`s. A `SupervisorHandle` works wherever an
`&ActorHandle` is expected, and `.into()` turns it into an `ActorHandle`.
Types of actors that do not supervise stay as they were.

`start_child` is the old `supervise` under a name that says what it does. The
child stops with its parent and is never restarted.

#### A supervisor that stops itself starts again

Under `Escalation::StopSupervisor` a supervisor stops when a child uses up
its restarts. Its own supervisor now starts it again if its restart policy
is `Permanent` or `Transient`. It used to stay down, because it reported
`TerminationReason::ParentShutdown`, which no policy restarts. The new
reason is `TerminationReason::Escalated`.

The compiler points at a `match` that names every reason. One with a `_`
arm still compiles, so look for those yourself. To keep such a supervisor
down, give it `RestartPolicy::Temporary`.

#### Many actors of one kind

To start thousands of actors of one kind, declare their handlers once in a
[`Behavior`](/docs/advanced/performance#many-actors-of-one-kind).

### 11.0.x → 11.1.0

Existing mailboxes, hosted actors and host-initiated `DeviceLink` streams
keep their APIs. To let firmware call a host, use `acton-core` 11.1 on the
board and `acton-reactive` 11.1 with `distributed,portable` on the
[gateway](/docs/distributed/device-links). Rebuild both halves of the
[ESP32 monitor](/docs/distributed/esp32-monitor). Its sample packet layout
and CSV changed to record where the thermostat ran.

For [durable device requests](/docs/distributed/transactions), enable
`ordered,portable` on the host. Configure the same scope and trusted
gateways on every voter before initializing storage. These grants are
part of the journal identity. Existing groups without device grants keep
their identity.

### 10.x → 11.0.0

Acton now schedules managed actors, timers, supervision, IPC sessions and
ordinary futures. An application that imports `acton_reactive::prelude::*`
and uses `#[acton_main]` already selects the new scheduler. Check for direct
uses of Tokio in the application, its clients and its tests.

#### Update dependencies and imports

Run `cargo add acton-reactive@11` and `cargo add --dev acton_test@11` in
the application. If your API exchanges ERNs or typed IDs, align direct
dependencies with `acton-ern` 4 and `mti` 2. For public addresses use
`agent-uri` 0.7 or the `distributed::AgentUri` re-export.

The prelude exports `acton_reactive::runtime`. The following operations
cover common migrations. Recheck signatures when you name concrete types.

| Earlier code | Acton 11 |
| --- | --- |
| `#[tokio::main]` | `#[acton_main]` for an Acton-owned program |
| `#[tokio::test]` | `#[acton_test]` from `acton_test::prelude` |
| `tokio::spawn(future)` | `runtime::spawn(future)` |
| `tokio::task::JoinHandle<T>` | `runtime::task::JoinHandle<T>` |
| `tokio::task::spawn_blocking(f)` | `runtime::task::spawn_blocking(f)` |
| `tokio::time::{sleep, timeout, interval}` | `runtime::time::{sleep, timeout, interval}` |
| `tokio::sync::mpsc::channel(n)` | `runtime::mpsc::channel(n)` |
| `tokio::sync::watch::channel(value)` | `runtime::sync::watch::channel(value)` |
| `tokio_util::sync::CancellationToken` | `runtime::sync::CancellationToken` |
| `tokio_util::task::TaskTracker` | `runtime::task::TaskTracker` |

If you implement `ActorHandleInterface`, return
`runtime::task::TaskTracker` from `tracker()`. The active runtime is
available through `runtime::Handle::try_current()`, which returns an
`Option`. Outside Acton, `runtime::Handle::current()` and `runtime::spawn`
use a shared process-wide runtime.

#### Choose who drives the application

```rust
use acton_reactive::prelude::*;
use std::time::Duration;

#[acton_main(worker_threads = 2)]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut app = ActonApp::launch_async().await;
    let task = runtime::spawn(async { 6 * 7 });
    let answer = runtime::time::timeout(Duration::from_secs(1), task).await??;
    assert_eq!(answer, 42);
    app.shutdown_all().await?;
    Ok(())
}
```

Omit `worker_threads` to use available parallelism. For a single driver,
choose `#[acton_main(flavor = "current_thread")]`. Synchronous callers can
use `ActonApp::launch()` and `runtime::block_on`. Call `shutdown_all`
before dropping the runtime so the actors can drain.

#### Update runtime attributes and tests

Both `#[acton_main]` and `#[acton_test]` reject unknown or repeated options.
Use a positive `worker_threads` count for a pool. Omit it when selecting
`flavor = "current_thread"`.

Import `acton_test::prelude::acton_test` and keep `acton_test` in your dev
dependencies, even if you previously imported the macro directly. Its
generated code refers to `::acton_test`. Write an `async fn` that returns
`()` or another type implementing `std::process::Termination`, such as
`Result<(), E>` with `E: Debug`. Rust now checks that return value.

Each test starts two workers by default. If the test deliberately catches
a panic, `#[acton_test(allow_panics)]` lets it inspect the failure. A panic
that escapes the test body still reaches Rust's test harness.

#### Check services that need a foreign runtime

Acton no longer re-exports Tokio. A library can require a Tokio context
even when its futures implement `Send`. For those handlers, install
[`acton_tokio::TokioContext`](/docs/advanced/integration) on an Acton
builder and keep the original I/O runtime running. A Tokio entry point on
its own does not enter this context on Acton workers. Standalone apps
can omit both adapters.

Unix IPC uses Acton tasks and `async-io` socket readiness. High-level
`IpcClient` and listener operations still use the same wire formats.
For raw connections, import `UnixStream`, `UnixListener` and `split` from
`acton_reactive::ipc::transport`. Protocol helpers use the `futures-io`
read and write traits. Choose signal handling in the application.

For devices, `acton-core` provides portable typed actors and
`acton-executor` provides fixed-capacity scheduling without `std`. The
`portable` feature exposes those actors to a managed app, which still
requires `std`. The separate `acton-embassy` crate is useful for
receiving messages from existing Embassy channels.

#### Choose features for communication and recovery

`ipc` still targets a Unix socket. For communication between machines, use
`distributed`. The `ordered` and `crdt` features each include it. `durable`
enables both policies. [Connect peers](/docs/distributed/connecting-nodes)
and [choose a policy](/docs/distributed/durable-actors) for the actors
whose state must survive node failures. Existing managed actors keep
their local inboxes, handlers and lifecycle.

### 9.x → 10.0.0

Update your dependency to `acton-reactive = "10"`. This release accepts Send-only
handler futures, shares the root registry between runtime clones, and separates
IPC admission deadlines from idle-read deadlines.

#### Handler futures no longer need `Sync`

An inline handler using `Reply::pending(async move { ... })` normally needs no
changes. It can now await futures returned by `#[async_trait]` methods, boxed
Send-only futures, and database clients without spawning an untracked task.
`mutate_on` still waits for its handler future before processing the next message.
Handler closures, messages, and actor state retain their existing bounds.

If you declared a handler's return type explicitly, remove `Sync` from the boxed
future to match the new callback signature:

```rust
// Before
// type HandlerFuture = Pin<Box<dyn Future<Output = ()> + Send + Sync>>;

// After
use std::{future::Future, pin::Pin};
type HandlerFuture = Pin<Box<dyn Future<Output = ()> + Send>>;
```

Apply the same change to explicitly boxed `Result` futures used by `try_act_on`
or `try_mutate_on`. A named function's return type must match the callback's
expected type; the fact that its future also implements `Sync` does not make
those two function signatures interchangeable.

#### IPC admission has its own timeout

`IpcTimeoutsConfig` has a new public `admission` field, in milliseconds. Add
`admission: 60_000` to complete struct literals, or use `..Default::default()`.
Update exhaustive destructuring patterns to include `admission` or `..`.

In TOML, the field is `admission_timeout_ms`. Existing files still parse, with a
60-second admission deadline. The `read_timeout_ms` setting now controls only
idle reads on established connections without subscriptions. It no longer
controls policy admission. To preserve a customized admission deadline from
9.x, explicitly set the new field to the old read-timeout value.

For a publish-only source that may legitimately remain silent indefinitely:

```toml
[timeouts]
admission_timeout_ms = 60000
read_timeout_ms = 0
subscription_read_timeout_ms = 0
```

Each zero disables only its own deadline. The default read timeout remains
60 seconds and the default subscriber read timeout remains disabled. Wire
formats are unchanged. See [IPC configuration](/docs/configuration).

#### Runtime clones now share all registered root actors

`runtime.clone()` and `actor.runtime().clone()` refer to the same root registry.
`actor_count()` includes roots registered through any clone, and `shutdown_all()`
stops them all. Code that accidentally relied on an actor surviving shutdown
through a different clone must use a separate runtime for that independent
lifecycle.

In v11 the count includes idle builders and live roots. Dropping a builder,
stopping it before startup or completing its task removes the registration.
Dropping a handle alone leaves a running actor alive. Await its stop when
using [temporary actors](/docs/actor-lifecycle#graceful-shutdown).

### 9.3.x → 9.4.0

Existing listener APIs and wire formats remain compatible. To enable authentication and authorization, implement `IpcSecurityPolicy` and start the listener with `start_ipc_listener_with_policy(config, policy)`. The application decides which peer credentials to accept and what admitted identities may do. See [IPC security policies](/docs/advanced/ipc) for trusted handler context, delivery authorization, and revocation.

### 9.2.x → 9.3.0

No changes are required for existing exact subscriptions. New `IpcClient::subscribe_patterns` and `unsubscribe_patterns` methods add case-sensitive prefix matching, such as `Order*`, and a catch-all `*`. Upgrade the server to 9.3.0 before using these methods. Existing `subscribe` strings remain literal, including strings containing `*`.

If you add pattern subscriptions, `unsubscribe(vec![])` clears both exact subscriptions and patterns. Use `unsubscribe_patterns(vec![])` to clear only patterns. See [prefix subscriptions](/docs/ipc-patterns#prefix-subscriptions-9-3-0) for syntax, limits, and delivery behavior.

### 8.x → 9.0

A major release. Most of it is additive, but there are compile errors to fix and **two silent behaviour changes** that no compiler will point at. Start with those.

#### Silent behaviour changes: read these first

**1. `unsupervise` now stops the child it releases.**

It previously retired the supervisor's record and left the actor running, contradicting its own documentation. The signature is unchanged, so nothing will fail to compile.

```rust
// Was: retires the record, child keeps running
// Now: retires the record AND stops the child
parent_handle.unsupervise(&child_ern).await?;

// If you relied on the child surviving, this is the replacement.
// It hands back the still-running child's handle.
let child = parent_handle.release(&child_ern).await?;
```

`unsupervise` also drops the child's IPC names, whichever way that child was registered. A name that resolves to a mailbox nobody is reading is the precise failure the IPC registry exists to prevent, so the names go with the actor.

**2. Cascading shutdown now reaches every supervised child.**

A child supervised through a **handle clone obtained after the parent started** used to be invisible to the parent's own task and simply outlived it, because `ActorHandle` stored its children in a map that was deep-copied on clone. Such a child is now stopped with its parent. (Since 9.2.1 the map is shared by every clone of a handle, so the parent's own task sees it too.)

If a child genuinely should outlive its supervisor, start it as a root actor instead of supervising it.

There is a narrower consequence worth checking. Children stopped by a cascading shutdown terminate with `TerminationReason::ParentShutdown`, and `RestartPolicy::Permanent` warrants a restart on a normal termination. The framework suppresses its own restart decisions during shutdown; **a hand-rolled `ChildTerminated` handler does not**. If you restart children from your own handler, check the reason:

```rust
supervisor.mutate_on::<ChildTerminated>(|actor, ctx| {
    if matches!(ctx.message().reason, TerminationReason::ParentShutdown) {
        return Reply::ready();   // we are on the way down
    }
    // ...
});
```

**3. A graceful stop drains its backlog again.**

An actor receiving `Terminate` now runs `before_stop`, closes its inbox, and works off the messages already queued behind the signal before stopping. This restores documented behaviour that was silently lost in 7.0.0. It means **more of your messages get handled during shutdown than in 8.x**, which is almost always what you wanted, but it is a change in observable behaviour. The drain is bounded: the inbox is closed first, so the backlog can only shrink.

#### Compile errors, and how to fix each

**`ActorConfig::new` no longer takes a parent, and no longer returns a `Result`.**

```rust
// Was
ActorConfig::new(id, None, broker)?                              // root
ActorConfig::new(Ern::with_root(name)?, Some(parent), broker)?   // child

// Now
ActorConfig::new(id, broker)                                     // root, infallible
ActorConfig::for_supervised_child(name, parent, broker)?         // child
```

Migration is mechanical: for a root, drop the `None` and the `?`; for a child, pass the plain **name** where the `Ern` used to be built, and keep the `?`.

The parent branch is deleted rather than patched, because that is where a real defect lived: children named `alpha` and `beta` came out with **identical** identifiers, and differed in practice only because each call happened to draw a fresh random suffix. See "identifiers" below.

**`ActorRuntime::ipc_expose` returns `Result<(), IpcNameInUse>`.**

Handle or `expect()` the result. It no longer silently replaces an existing registration, because overwriting redirected traffic away from an actor that was already serving, with no way for it to learn it had been displaced.

```rust
runtime.ipc_expose("prices", handle)?;
```

Release a name with `ipc_hide` if you intend to reuse it. `ipc_rebind` still overwrites, deliberately: that is the supervision engine repointing a name it already owns at a restarted incarnation.

`expose_for_ipc()` remains infallible and still returns `&mut Self`; a conflict is logged at `error!` with both actors named, and the actor starts but is not reachable under that name.

**`IpcError` is now `#[non_exhaustive]`.**

A `match` listing every variant stops compiling. Add a wildcard arm. This is a one-time cost: later variants are additive and will not break it again. The same applies to `SystemSignal`, and to the new `AskError`.

**`SubscriptionManager::register_connection` takes a third argument**, `peer: Option<PeerCredentials>`. Pass `None` if you do not need the identity of the connecting process.

#### Identifiers and IPC names changed

**`expose_for_ipc()` now registers the name you chose.** The old name embedded a `UUIDv7` regenerated on every process start, so it differed on every run and no client, config file or script could ever have named it. **No working program can have depended on the old value.**

| Actor | Was | Now |
|---|---|---|
| `new_actor_with_name("prices")` | `prices_01kyww2gfb…` | `prices` |
| child `"alpha"` of `prices` | `prices_01kyww2gfb…` | `prices/alpha` |
| child `"beta"` of `prices` | `prices_01kyww2gfb…` | `prices/beta` |

The middle column is not a typo. Every child of one parent registered under the same name and each silently replaced the last, along with the parent itself.

**`create_child` now keeps the name you gave it.** Its `Ern` is `<parent-ern>/<name>`, and the same parent and name always produce the same identifier. Previously the child's name contributed nothing at all.

**A supervision chain is limited to `MAX_SUPERVISION_DEPTH` (10) levels.** Exceeding it now names the child that was refused instead of surfacing a generic identifier error.

#### The framework now restarts supervised children

This is the headline feature, and it **cannot affect any existing program**. A supervisor can only rebuild a child it holds a blueprint for, and blueprints reach the registry only through `supervise_with` and `supervise_deferred`, neither of which has appeared in a released version. Children adopted through `supervise()` have no blueprint and are left down exactly as before.

**That firewall stops applying the moment you migrate a child.** When you do, **delete your hand-rolled restart for that child**, or it will come back twice: once from your handler and once from the framework.

```rust
// Before: adopt an already-built actor. Never restarted.
let child_handle = parent_handle.supervise(child).await?;

// After: register a blueprint. Restarted from it on failure.
let config = ActorConfig::for_supervised_child("worker", parent_handle.clone(), None)?
    .with_restart_policy(RestartPolicy::Permanent);

let child = parent_handle
    .supervise_with::<Worker>(&runtime, config, |actor| {
        actor.mutate_on::<Task>(handle_task);
    })
    .await?;
```

Note what `supervise_with` returns: a **`SupervisedChild`**, not an `ActorHandle`. A handle names one incarnation and goes stale across a restart, silently. Store the `SupervisedChild` and call `current()` at the point of use.

Inside a handler, use `supervise_deferred`, which records the child and queues its start rather than awaiting it on the supervisor's message loop.

**`with_supervision_strategy` and `with_restart_limiter` are no longer deprecated**, because they are now read. Their deprecation notices used to advise hand-rolling a `ChildTerminated` handler, which would now cause exactly the double-restart described above.

`OneForAll` and `RestForOne` are carried out rather than planned and ignored. `ActorConfig::with_escalation` makes `Escalation` reachable; it decides what a supervisor does once a child exhausts its restart allowance. See [Supervision Basics](/docs/core-concepts/supervision-basics).

#### New: ask

`send` returns `()`, so a caller had no way to learn a message had been processed. Awaiting a result meant hand-rolling a channel per call site, or sleeping and hoping.

```rust
// Before: a client actor, a hand-addressed envelope, a response handler, a sleep
let query = client_handle.create_envelope(Some(counter_handle.reply_address()));
query.send(GetCount).await;
tokio::time::sleep(Duration::from_millis(100)).await;

// After
let count = counter_handle.ask(GetCount).await?;
```

Make a message askable by implementing `Request`:

```rust
impl Request for GetCount {
    type Response = Count;
}
```

Existing handlers answer through the same reply envelope. A mutable
query can replace a sleep in tests that need earlier handler futures on
that actor to finish. Read-only futures can finish out of order.

An actor awaiting a reply inside `mutate_on` cannot handle another
message until that wait ends. Ask an independent peer or arrange to
receive the response in a later turn. A self-request or circular wait
can exhaust the 30-second default deadline.

`IpcClient::actor` gives the same call across a process boundary, with the added bounds a wire form requires:

```rust
let count: Count = handle.ask(GetCount).await?;                  // local
let count: Count = client.actor("counter").ask(GetCount).await?; // remote
```

#### New: FlushBroadcasts

`broadcast` completes when the broker has the message, not when subscribers do, and a broadcast cannot answer for itself. `broker.ask(FlushBroadcasts).await` answers once every earlier broadcast is sitting in every subscriber's inbox.

**`shutdown_all` now does this for you** before signalling anything, so broadcasting and then shutting down is no longer a race. You need an explicit flush only when asserting before shutdown, or when the broadcast has not been issued yet.

#### Defaults and configuration

- **`max_connections` now defaults to 1024**, up from 100. If you were relying on the old default as a resource ceiling, set `limits.max_connections` explicitly.
- **`IpcConfig::load()` prefers `$XDG_CONFIG_HOME/acton/<app_name>/ipc.toml`**, falling back to the shared `$XDG_CONFIG_HOME/acton/ipc.toml`. The shared path still loads, so no action is required.
- **A refused connection now says why.** A server at its connection limit writes a typed error before closing, and the client reports `IpcError::ConnectionLimitReached { limit }` instead of `Broken pipe` on the first write. Nothing changes on the wire.

#### Also new

`BrokerRef`, `ParentRef` and `SystemSignal` are exported from the prelude. All three were already `pub` but lived in private modules, so they were unnameable from outside the crate even though public signatures referred to them.

`SupervisedChild`, `SupervisionStatus`, `SupervisionState`, `SupervisionError`, `Escalation`, `PeerCredentials`, `IpcNameInUse`, `ConfigSource`, and the `ChildSupervised` / `ChildRestarted` / `SupervisionEscalated` broker events are all new. See the [changelog](https://github.com/Govcraft/acton-reactive/blob/main/acton-reactive/CHANGELOG.md) for the full list.

### 8.0 → 8.1

An additive release — existing code keeps working.

**Channel-based `IpcClient`.** IPC clients no longer need to hand-roll the wire protocol. `IpcClient` splits the socket into reader and writer tasks and gives you `send`, `request`, `subscribe`, `discover`, and `disconnect` over channels:

```rust
use acton_reactive::ipc::{IpcClient, IpcConfig, IpcEnvelope};

let client = IpcClient::connect(IpcConfig::load().socket_path()).await?;
let response = client.request(IpcEnvelope::new_request(
    "prices", "GetPrice", serde_json::json!({ "symbol": "ACTON" }),
)).await?;
```

The lower-level `acton_reactive::ipc::protocol` functions still exist; you just rarely need them now.

**`read_timeout_ms = 0` means "no timeout".** Zero is a sentinel in both `read_timeout_ms` and `subscription_read_timeout_ms` — an idle connection is never reaped. `subscription_read_timeout_ms` already defaults to `0`, so long-lived subscriber clients stay connected. See [Troubleshooting](/docs/reference/troubleshooting).

**MessagePack serialization is named.** The `ipc-messagepack` feature now uses named field serialization, which makes it interoperate correctly with `skip_serializing_if`.

### 7.x → 8.0

**Sync handler variants.** `mutate_on_sync` and `act_on_sync` register handlers that return `()` instead of a boxed future, skipping the `Box::pin(async move {})` allocation on every dispatch. If a handler has no `.await` in it, switch:

```rust
// Before
builder.mutate_on::<Increment>(|actor, _ctx| {
    actor.model.count += 1;
    Reply::ready()
});

// After — same behavior, no future allocated
builder.mutate_on_sync::<Increment>(|actor, _ctx| {
    actor.model.count += 1;
});
```

The async variants are unchanged and still correct — this is an optimization, not a required migration.

**Handler panics are now caught by default.** The new `catch-handler-panics` feature is **on by default**. A panicking handler is caught, logged, and the actor keeps running. If you relied on a panic taking an actor down, that no longer happens; opt out with:

```toml
[dependencies]
acton-reactive = { version = "8", default-features = false }
```

**`acton-ern` 2.0.** ERNs come from `acton-ern` 2.x. If you depend on `acton-ern` directly, bump it to `2` to avoid two incompatible copies in your tree. It's re-exported from the prelude, so most code needs no change.

**Internal reactor maps moved from `DashMap` to `HashMap`.** No API change — handler registration happens before start, so the lock-free map bought nothing. You may notice slightly lower dispatch overhead.

---

## From Akka (Scala/Java)

| Akka | Acton Reactive |
|------|----------------|
| `ActorSystem` | `ActonApp` |
| `Actor` trait | `#[acton_actor]` struct |
| `receive` | `mutate_on` / `act_on` handlers |
| `ActorRef` | `ActorHandle` |
| `tell` (!) | `handle.send(msg).await` |
| `ask` (?) | `handle.ask(request).await` |
| `Props` | Actor builder |
| `context.spawn` | `parent_handle.supervise_with(...)` |
| `PoisonPill` | `handle.stop()` |
| `EventBus` | `runtime.broker()` |

### Key Differences

**No behavior switching**: Acton actors don't change their message handlers at runtime. Use state enums instead:

```rust
#[acton_actor]
struct StateMachine {
    state: State,
}

enum State {
    Idle,
    Processing,
    Done,
}

builder.mutate_on::<Event>(|actor, envelope| {
    match actor.model.state {
        State::Idle => { /* idle behavior */ }
        State::Processing => { /* processing behavior */ }
        State::Done => { /* done behavior */ }
    }
    Reply::ready()
});
```

Use `supervise_with` to give a parent a reusable child blueprint. The framework carries out eligible restarts under the configured strategy and restart limit. A child started with `start_child` has no blueprint to replay. See [Supervision basics](/docs/core-concepts/supervision-basics).

For request and reply, implement `Request` on the message. The caller awaits `handle.ask(request)`. The handler sends the declared response through `ctx.reply_envelope()`.


---

## From Actix (Rust)

| Actix | Acton Reactive |
|-------|----------------|
| `Actor` trait | `#[acton_actor]` struct |
| `Handler<M>` impl | `mutate_on::<M>` / `act_on::<M>` |
| `Addr<A>` | `ActorHandle` |
| `do_send` | `handle.send(msg).await` |
| `send().await` | `handle.ask(request).await` |
| `Context` | `ManagedActor` + `MessageContext` (the two handler args) |
| `Arbiter` | Acton runtime selected at application startup |
| `System::new()` | `ActonApp::launch_async().await` |

### Key Differences

**Builder pattern**: Actix uses trait implementations; Acton uses a builder:

```rust
// Actix
impl Handler<Increment> for Counter {
    type Result = ();
    fn handle(&mut self, msg: Increment, ctx: &mut Context<Self>) {
        self.count += 1;
    }
}

// Acton
builder.mutate_on::<Increment>(|actor, _envelope| {
    actor.model.count += 1;
    Reply::ready()
});
```

**Envelope-based handlers**: Handlers receive envelopes, not raw messages:

```rust
builder.mutate_on::<MyMessage>(|actor, envelope| {
    let msg = envelope.message();  // Access the message
    Reply::ready()
});
```

**Async handlers are explicit**: Use `Reply::pending` for async work:

```rust
builder.act_on::<Query>(|actor, envelope| {
    let reply = envelope.reply_envelope();
    Reply::pending(async move {
        let data = fetch_data().await;
        reply.send(QueryResponse(data)).await;
    })
});
```

---

## From Tokio Actors (manual implementation)

If you've built actors manually with Tokio channels:

| Manual | Acton Reactive |
|--------|----------------|
| `mpsc::channel` | Built into framework |
| `tokio::spawn` + loop | `builder.start().await` |
| Match on message enum | Typed handlers |
| Manual state management | `actor.model` |
| Manual shutdown logic | `runtime.shutdown_all()` |

### Key Differences

**No message enum matching**: Each message type gets its own handler:

```rust
// Manual Tokio
loop {
    match rx.recv().await {
        Some(Msg::Increment) => count += 1,
        Some(Msg::GetCount(tx)) => tx.send(count),
        None => break,
    }
}

// Acton
builder
    .mutate_on::<Increment>(|actor, _envelope| {
        actor.model.count += 1;
        Reply::ready()
    })
    .act_on::<GetCount>(|actor, envelope| {
        let count = actor.model.count;
        let reply = envelope.reply_envelope();
        Reply::pending(async move {
            reply.send(CountResponse(count)).await;
        })
    });
```

**Reply envelope pattern**: Use envelopes instead of oneshot channels:

```rust
// Manual: include response channel
struct GetCount(oneshot::Sender<i32>);

// Acton: use reply envelope
builder.act_on::<GetCount>(|actor, envelope| {
    let count = actor.model.count;          // copy out first
    let reply = envelope.reply_envelope();
    Reply::pending(async move {
        reply.send(CountResponse(count)).await;
    })
});
```

{% callout type="warning" title="Copy state out before the async block" %}
`Reply::pending` produces a `'static` boxed future, so you cannot borrow `actor` inside it — `reply.send(CountResponse(actor.model.count))` won't compile. Read what you need into a local *before* the `async move`, as above.
{% /callout %}

---

## From Orleans (.NET)

| Orleans | Acton Reactive |
|---------|----------------|
| Grain | Actor |
| `IGrain` interface | `#[acton_actor]` struct |
| `GrainClient` | `ActorHandle` |
| Silo | `ActonApp` (single process) |
| Virtual actors | Not supported (explicit spawn) |
| Grain persistence | Manual (store in state) |

### Key Differences

**Not virtual actors**: Acton actors must be explicitly created. There's no automatic activation on first call.

Keep `ActorHandle` inside one runtime. For network access use a
[distributed export](/docs/distributed/connecting-nodes), a canonical
`agent://` URI and a `RemoteActor`. [Ordered actors](/docs/distributed/durable-actors)
place a primary among fixed voters and can elect a replacement. The
application creates or resumes each participating replica explicitly.

---

## From Erlang/Elixir

| Erlang/Elixir | Acton Reactive |
|---------------|----------------|
| `spawn` | `builder.start().await` |
| `pid` | `ActorHandle` |
| `send` (!) | `handle.send(msg).await` |
| `receive` | Handler closures |
| `GenServer` | Actor with handlers |
| Supervisor | Parent actor |
| OTP Application | `ActonApp` |

### Key Differences

**Typed messages**: No pattern matching on arbitrary terms. Each message is a typed struct:

```rust
#[acton_message]
struct Ping;

#[acton_message]
struct SetValue { value: i32 }
```

**No hot code reloading**: Rust is compiled. Actors can't change code at runtime.

Choose `OneForOne`, `OneForAll` or `RestForOne` on the supervisor. The child’s restart policy determines which terminations trigger recovery. Keep the `SupervisedChild` returned by `supervise_with` to observe or await a replacement.

**No links/monitors**: There's no `link`/`monitor` distinction. A child notifies its parent — and only its parent — provided it was created with a parent reference in its `ActorConfig`.

---

## General Migration Tips

1. **Start small**: Port one actor at a time
2. **Map your messages**: Create `#[acton_message]` structs for each message type
3. **Identify mutation**: Separate read-only handlers (`act_on`) from state-changing ones (`mutate_on`)
4. **Skip the future when you can**: Handlers with no `.await` should use `mutate_on_sync` / `act_on_sync`
5. **Handle async differently**: Use `Reply::pending` for async work — and remember the future must be `Send + 'static`
6. Implement `Request` for each query. Call `ask` and reply through the envelope.
7. Register a blueprint with `supervise_with` for children that should restart.

---

## Need Help?

If you're stuck migrating from a specific framework, [open an issue](https://github.com/Govcraft/acton-reactive/issues) with your use case.
