# Supervision and restarts in Acton Reactive 11.1.0

Blueprint supervision has restarted actors since 9.0. Remove application
restart loops when adopting it. By default Acton catches handler panics
and logs them without ending the actor. A returned handler error also leaves
the actor running. Plan recovery around actual termination.

## Building a restartable child

Give the supervisor a **blueprint** that sets up a new state and
handlers each time it runs.

```rust
let config = ActorConfig::for_supervised_child(
    "worker",
    parent_handle.clone(),
    Some(runtime.broker()),
)?;
let mut child = parent_handle
    .supervise_with::<WorkerState>(&runtime, config, |worker| {
        worker.mutate_on::<Job>(|_, _| Reply::ready());
    })
    .await?;
```

Construct each incarnation's initial state and handlers inside the closure.
Immutable configuration captured by the blueprint can live for the full
supervision lifetime. Avoid capturing transient request payloads. Retired
child slots persist in the supervisor in 11.1.0.

```rust
pub async fn supervise_with<S: Default + Send + Debug + 'static>(
    &self,
    runtime: &ActorRuntime,
    config: ActorConfig,
    configure: impl Fn(&mut ManagedActor<Idle, S>) + Send + Sync + 'static,
) -> Result<SupervisedChild, SupervisionError>
```

Use `supervise_deferred` when a supervisor registers a child from its own
mutable handler. Awaiting `supervise_with` on its own handle waits for an
acknowledgment that requires the blocked mailbox.

```rust
pub fn supervise_deferred<C>(
    &mut self,
    config: ActorConfig,
    configure: impl Fn(&mut ManagedActor<Idle, C>) + Send + Sync + 'static,
) -> Result<SupervisedChild, SupervisionError>
```

The next mailbox turn launches the child. Return from the handler before
waiting for it. Never await `wait_running()` inside the registering handler.
The supervisor can react to a ready message from the child. Starting the
child does not imply its `after_start` initialization has finished.

## Following a child across restarts

An `ActorHandle` names **one incarnation**. Sending through a stale
handle returns `()`. Use `ask` or a fallible envelope when failure must
be visible.

```rust
pub fn current(&self) -> Option<ActorHandle>          // latest published handle, if present
pub fn status(&self) -> SupervisionStatus
pub async fn wait_running(&mut self) -> Result<ActorHandle, SupervisionError>
pub async fn wait_generation(&mut self, generation: RestartGeneration) -> ...
pub async fn wait_for(&mut self, ...) -> ...
```

Use `Option<SupervisedChild>` for a single child in a derived-default
model or a collection for several children. `current()` is a snapshot,
so check for `None` and handle delivery failure even after getting a handle.
For proof of a restart, capture the next generation before triggering it
and wait for that generation or later. See [testing.md](testing.md).

## Restart policy: should this child come back?

Set per child via `config.with_restart_policy(..)`.

| `RestartPolicy` | Comes back after |
|---|---|
| `Permanent` (default) | normal and abnormal termination, except parent shutdown |
| `Temporary` | never |
| `Transient` | panic or unexpected inbox closure |

## Supervision strategy: which children are affected?

Set on the supervisor via `config.with_supervision_strategy(..)`.

| `SupervisionStrategy` | On a child's termination |
|---|---|
| `OneForOne` (default) | restart just that child |
| `OneForAll` | stop and restart every child |
| `RestForOne` | restart that child and everything started after it |

`NoRestart` and `Escalate` are `SupervisionDecision` variants. Choose one
of the three strategies above when configuring the supervisor.

`RestForOne` is the right choice for a pipeline where later stages depend on
earlier ones.

Group restarts (`OneForAll`, `RestForOne`) stop children in reverse start
order, apply **one** backoff for the whole group rather than per child, and
leave a sibling without a blueprint stopped. This includes children
adopted through the legacy `supervise()` path.

## Restart limiter: stopping a crash loop

The engine uses the child's limiter, then the supervisor's setting, then
the framework defaults. The default limiter is enabled. This example
allows three restarts per window.

```rust
let config = ActorConfig::for_supervised_child(
    "worker",
    parent_handle.clone(),
    Some(runtime.broker()),
)?
.with_restart_limiter(RestartLimiterConfig {
    max_restarts: 3,
    ..Default::default()
});
```

On exhaustion check the terminal status for `SupervisionError::RestartLimit`.

## Escalation

`Escalation::NotifyParent` (tell the grandparent and keep going) or
`Escalation::StopSupervisor` (this supervisor cannot do its job without the
child, so take it down too). A supervisor that stops this way reports
`TerminationReason::Escalated`, and its own supervisor starts it again unless
its policy is `Temporary`. Supervision nests 10 levels deep. Set
`max_supervision_depth` under `[limits]` in `config.toml` for more.

## Observing a child

Use `SupervisedChild::status()`, `wait_for` or `wait_generation` to observe
the engine's decisions. The supervisor can handle `ChildTerminated` directly
after internal bookkeeping. With `Escalation::NotifyParent`, the supervisor's
parent receives `SupervisionEscalated` directly. Guard on
`TerminationReason::ParentShutdown` for planned cascade shutdowns.

A replacement can exit before its startup report reaches the supervisor.
The v11 engine keeps an early termination notice and processes it for
the matching incarnation after the report. The configured restart policy
and limit still apply. A generation change alone cannot confirm that a
client has reconnected. Wait for a successful operation or explicit
readiness signal from the current generation.

In 11.1.0 the existence of the `ChildSupervised` and `ChildRestarted` types
does not mean the restart engine publishes them through the broker.
Rebuild state or connections inside the child blueprint. For network
access use `Export::supervised`. For recovery of acknowledged state
after losing a node, choose a [replication policy](durability.md).

## `unsupervise` vs `release`

Call these from outside the supervisor's own handler. Both wait for that
supervisor to process an inbox message.

| Call | Effect |
|---|---|
| `unsupervise(&child_id)` | detaches **and stops** the child |
| `release(&child_id)` | detaches and leaves it running; returns `Result<Option<ActorHandle>>` |

In 8.x, `unsupervise` only detached. Code that used it to hand off a still-live
actor now kills it, and nothing warns you.

## The legacy path

The legacy `supervise(child)` accepts a `ManagedActor<Idle, S>`, starts
the child and registers its handle. It cannot recreate that child. Use
`supervise_with` or `supervise_deferred` for restartable children.
