# Migrating to 12.0.0

Start with the application's lockfile and targets. Upgrade `acton-reactive`
and the `acton_test` dev dependency to 12. Align direct `acton-ern` and
`mti` dependencies with 4 and 2 when exchanging those types. Use
`distributed::AgentUri` or `agent-uri` 0.7 for public addresses.

## From 11.x

An `ActorHandle` is one shared pointer. Replace `handle.broker.as_ref()`
with `handle.broker()`. The `parent` field is gone because the runtime
never set it. Ask the `ManagedActor` with `actor.parent()`. Store plain
handles, since an `Arc<ActorHandle>` saves nothing.

`ActorConfig::with_restart_limiter` accepts `impl Into<Arc<RestartLimiterConfig>>`
and is no longer a `const fn`. Share one `Arc` between many children. For
thousands of actors of one kind, declare a [`Behavior`](api.md#handlers).

Only an actor made with a strategy can restart children, and
`SupervisionStrategy` has no default. Replace `new_actor::<Pool>()` with
`new_supervisor::<Pool>(strategy)` where the handle calls `supervise_with`,
and `new_actor_with_config` with `new_supervisor_with_config`. Choose the
strategy from how the children depend on each other. An old supervisor that
never set one ran as `OneForOne`. `with_escalation` needs a strategy first.
Rename `handle.supervise(child)` to `start_child`, and write
`supervise_with::<Worker, _>`. Name the types `SupervisorConfig`,
`SupervisorHandle`, `ManagedActor<Idle, Pool, Supervising>` and
`SupervisedChild<Supervising>` for supervisors only. Add
`TerminationReason::Escalated` to exhaustive matches.

One change compiles silently. A supervisor that stops itself under
`Escalation::StopSupervisor` now reports `Escalated`, and its own supervisor
restarts it under `Permanent` and `Transient`. It used to stay down. Check
`match` arms with `_`, and use `RestartPolicy::Temporary` to keep it down.

## From 11.0.x

Existing host-initiated device streams keep their APIs. Pin a minimum of
11.1 on both sides for [device-initiated calls](portable.md). Upgrade both
halves of the ESP32 monitor together. Its sample uses alias 254 for readings
and adds an `execution` column to the CSV. To authorize new durable device
callers, provision the same grants on all voters before creating storage.
The roster contributes to the journal identity.

## From 10.x

Acton drives the program and tests through its own scheduler. The prelude
exports `runtime`. Update explicitly named types too.

| Previously | Acton 11 |
|---|---|
| `#[tokio::main]` | `#[acton_main]` |
| `#[tokio::test]` | `#[acton_test]` from `acton_test::prelude` |
| `tokio::spawn` | `runtime::spawn` |
| `tokio::task::{JoinHandle, spawn_blocking}` | `runtime::task::{JoinHandle, spawn_blocking}` |
| `tokio::time` for sleep, timeout or interval | `runtime::time` |
| `tokio::sync::mpsc` | `runtime::mpsc` |
| `tokio::sync::watch` | `runtime::sync::watch`, initialize the sender explicitly |
| `tokio_util::sync::CancellationToken` | `runtime::sync::CancellationToken` |
| `tokio_util::task::TaskTracker` | `runtime::task::TaskTracker` |

Custom `ActorHandleInterface::tracker` implementations must return
`runtime::task::TaskTracker`. Use `runtime::Handle::try_current()` for an
`Option`. Outside Acton, `runtime::Handle::current()` and `runtime::spawn`
use a shared runtime.

Check both runtime attributes for unknown or duplicate options. Choose
`flavor = "current_thread"` alone or pass a positive `worker_threads` count
for a pool. A test uses two workers by default. Keep `acton_test` as a
dev dependency because the macro generates absolute `::acton_test` paths.
Put `#[acton_test]` on an `async fn` returning `()` or a type implementing
`std::process::Termination`. Rust checks the result. Reserve
`#[acton_test(allow_panics)]` for tests that intentionally catch panics.

Check runtime-specific I/O separately. A library can require its original
drivers even if a future is `Send`. For an existing Tokio service keep its
runtime alive and install `acton_tokio::TokioContext` on the Acton builder.
Use the separate `acton-embassy` adapter to receive from an existing Embassy
channel. Standalone Acton programs can omit both adapters.

For Unix IPC raw sockets, use `acton_reactive::ipc::transport` and
`futures-io` traits. For network calls, explicitly export typed operations
to pinned peers. Choose `ordered` for majority-backed state or `crdt` for
offline updates. These features bring in `distributed`. See
[networking](distributed.md) and [durability](durability.md).

## Earlier changes from 9.x to 10.0

- Handler futures need `Send + 'static`, not `Sync`. Remove `Sync` from explicit
  boxed handler return signatures to match the changed callback type. Inline
  `Reply::pending` handlers normally need no changes. Closure and message bounds
  are unchanged.
- `IpcTimeoutsConfig` gains `admission: u64`. Update full literals and patterns.
  TOML uses `admission_timeout_ms`, default 60000; zero disables admission only.
  `read_timeout_ms` now controls established idle connections only. Explicitly
  set admission to preserve a customized 9.x read-timeout admission deadline.
- Runtime clones share their root registry. `shutdown_all` reaches actors
  registered through any clone. Use separate runtimes for independent
  lifecycles. In v11, dropping an idle builder or completing a root task
  unregisters it. Await `stop` when a running actor has finished its job.
  Dropping a live handle alone does not stop the task. Treat `actor_count`
  as the current registration count, never a cumulative creation count.

## Earlier changes from 8.x to 9.0

## Start here: the changes no compiler will catch

These compile fine and behave differently. They are the reason a "just bump the
version" upgrade goes wrong.

**1. `unsupervise` now stops the child.** In 8.x it only detached. Code that
used it to hand a still-running actor to someone else now kills it. Use
`release` to detach and keep the child alive; it returns
`Result<Option<ActorHandle>>`.

**2. Supervision actually restarts things now.** In 8.x
`with_supervision_strategy` and `with_restart_limiter` recorded intent that
nothing read, so many codebases hand-rolled a restart loop on top. In 9.0 the
engine reads them. A child migrated to `supervise_with` plus a surviving
hand-rolled restart comes back **twice**.

The firewall: children adopted through `supervise()` (now `start_child`) have no
blueprint and are never restarted by the engine, so nothing already shipped
changes behaviour on its own. That protection ends the moment you migrate a
child, at which point the old restart logic has to go.

**3. Cascading shutdown reaches further.** It now includes children supervised
via a handle clone taken after start, which 8.x missed.

**4. A graceful stop drains its backlog again.** Messages already queued are
processed before the actor stops, rather than being dropped.

## Changes the compiler will catch

**`ActorConfig::new` takes two arguments**, not three:

```rust
// 8.x
ActorConfig::new(id, Some(parent), broker)
// 9.x
ActorConfig::new(id, broker)                                  // Ern, Option<BrokerRef>
ActorConfig::for_supervised_child(name, parent, broker)?      // for children
```

`for_supervised_child` also enforces `MAX_SUPERVISION_DEPTH`, returning an
error rather than building an over-deep identifier.

**`ipc_expose` returns a `Result`.** Handle it rather than discarding it.

## New in 9.0, and worth adopting

**`ask` and `Request`.** Request/response without a client actor and without a
response handler:

```rust
impl Request for GetCount { type Response = Count; }
let count = handle.ask(GetCount).await?;
```

This is the change with the widest blast radius on code *quality*, because it
removes the main reason tests reached for `sleep`. See `testing.md`.

Use `ask` at application boundaries. Awaiting it in a handler can block
mailbox progress. Self-asks and cycles can time out. Use
`ctx.new_envelope(&peer.reply_address())` to receive a reply as a message.

**`FlushBroadcasts`.** The broker replies with `BroadcastsFlushed` after
attempting earlier local fan-out. Use a subsequent mutable query on the
recipient to check that it processed the event.

**`SupervisedChild`.** An `ActorHandle` refers to one incarnation.
`current()` gives the latest published handle or `None`. To prove that a
restart occurred, capture the next generation before the transition and
use `wait_generation`. See [testing.md](testing.md).

**The restart engine.** `supervise_with` / `supervise_deferred`, restart
policies, supervision strategies, the restart limiter, escalation. See
`supervision.md`.

## Suggested order

1. Bump the version and fix what fails to compile (`ActorConfig::new`,
   `ipc_expose`).
2. Grep for `unsupervise` and decide, per call site, whether you meant
   `release`.
3. Grep for hand-rolled restart logic and leave it alone for now. It still
   works, because `supervise()` (now `start_child`) children are not restarted by the
   engine.
4. Migrate children to `supervise_with` **one at a time**, deleting that
   child's hand-rolled restart logic in the same change.
5. Replace test sleeps with `ask` and `FlushBroadcasts` barriers. Verify each
   converted test by breaking the behaviour it names and confirming it fails.
