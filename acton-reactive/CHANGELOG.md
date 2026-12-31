# Changelog

All notable changes to `acton-reactive` are documented here.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [12.1.0] - 2026-12-30

Stopping actors no longer fills the log with failed deliveries. Work on an
actor's tracker stays on that actor's runtime. A listener with a security
policy no longer loses fire-and-forget messages when their connection
closes. No application has to change.

### Fixed

- A listener started with an `IpcSecurityPolicy` no longer drops
  fire-and-forget messages it had accepted when the connection that sent them
  closes. They reach the actor, as they always did on a listener without a
  policy. A handler for such a message can now see
  `IpcConnectionContext::is_revoked()` return `true`, because its connection
  has closed. Requests and streams are still skipped once their caller is
  gone. Revoking an open connection or stopping the listener still skips
  everything the session left queued. Revoking a connection that has already
  closed has no effect on the messages it left behind.
- A supervised child that ends right after its first start is no longer
  stopped a second time. Its termination can reach the supervisor before the
  report that it started. The supervisor then warned that it "no longer
  supervises" the child, and stopping it again could log
  `Message delivery failed`.
- The same warning no longer comes when the supervisor releases such a child
  from its `ChildTerminated` handler before the report arrives. A child that
  is released while it still runs is stopped with the warning, as before.
- Stopping an actor that is already stopping waits for it, as before, and no
  longer logs `Message delivery failed`.
- A supervisor that stops no longer logs `Message delivery failed` for every
  child it stops. It closes its mailbox first, and each child then told it
  that it had ended.
- A broadcast that finds a subscriber stopping no longer logs
  `Message delivery failed`. The subscriber has stopped listening.
- Work spawned on an actor's `tracker()` runs on the actor's own runtime,
  whoever spawns it. From a thread outside that runtime it ran on the
  process-wide one, which has none of the thread context an application
  installs with `thread_context`. A client that needs Tokio panicked there
  with "there is no reactor running", and dropping the actor's runtime did
  not end the work.

### Added

- `TaskTracker::on` creates a group whose work runs on a given runtime, and
  `TaskTracker::runtime` says which one a group uses.

## [12.0.1] - 2026-12-24

Messages cross threads faster and an uneven load finishes sooner. Nothing
in the API changed, so no application has to change.

### Changed

- An actor takes its whole mailbox backlog under one lock. Sending across
  threads takes about 14% less time and a burst about 30% less. Each actor
  uses about 180 bytes more, for a counter that needs its own cache line.
- A sender blocked on a full mailbox no longer wakes a sleeping worker for
  every freed slot while its reader still has mail in hand. The reading
  worker runs the sender when its own poll ends, or an idle worker takes it
  sooner. A batch with a few very busy actors takes about 22% less time.
  With every other worker asleep, the sender can now wait until the reader's
  current handler returns.
- A top-level actor whose name is lowercase letters and underscores gets its
  identifier without a system call. The random part comes from a keyed hash
  that each thread seeds from the system once. Identifiers keep their
  format, and starting and stopping an actor takes about 7% less time. A
  process that forks without `exec` shares the key with its child.

## [12.0.0] - 2026-12-22

Actors run in a browser and in WebAssembly modules, a supervisor names its
strategy when you create it, and an actor takes about half the memory it
did. The compiler finds the changes that an application has to make, except
one: a supervisor that stops itself over a child may now start again. See
the [upgrade guide](https://govcraft.github.io/acton-reactive/docs/reference/migration-guide).

### Added

- Managed actors, timers and supervision run in a WebAssembly module on
  `wasm32-wasip1` with the default features or `portable`. The thread
  inside `#[acton_main]` or `runtime::block_on` polls every actor and
  fires timers, because the target has no worker pool or timer thread.
  `make check-wasi` runs the checks in wasmtime.
- The `web` feature and the new `acton-web` crate run managed actors on
  `wasm32-unknown-unknown` in a browser or Node. `acton_web::spawn`
  starts an async entry point and schedules the runtime on the
  JavaScript event loop without blocking it.
- `Runtime::turn` and `Runtime::on_wake` in `acton-executor` let any host
  event loop drive a current-thread runtime. `runtime::turn` and
  `runtime::on_wake` do the same for the process-wide runtime.
- `runtime::sync::oneshot` carries a single value from one task to another.
- `Behavior` declares handlers and lifecycle hooks once, and
  `ManagedActor::follow` lets any number of actors share them. An actor
  with a dozen handlers of its own spends about a kilobyte on the table.
  One that follows a behavior spends a pointer.
- `runtime::sync::CancellationToken::never` gives an operation a token
  that nothing can cancel. It allocates nothing.
- `max_supervision_depth` in the `[limits]` table of `config.toml` sets how
  many levels of supervised children may nest. It is `MAX_SUPERVISION_DEPTH`
  (10) by default, and existing `[limits]` tables may leave it out. Code that
  builds a `LimitsConfig` field by field has to name it.

### Changed

- **Breaking:** a supervisor's strategy is part of its type. Make one with
  `ActorRuntime::new_supervisor`, `new_supervisor_with_name` or
  `new_supervisor_with_config`. Only it has `supervise_with` and
  `supervise_deferred`, so an actor without a strategy that tries to restart
  children no longer compiles. It used to run as `OneForOne`.
  - `with_supervision_strategy` turns an `ActorConfig` into a
    `SupervisorConfig`, the only configuration with `with_escalation`.
  - Starting a supervisor returns a `SupervisorHandle`, which dereferences to
    and converts into an `ActorHandle`.
  - `SupervisedChild` has a role as well. For a child that supervises, it is
    `SupervisedChild<Supervising>`, and `current` and `wait_running` return a
    `SupervisorHandle`.
  - `supervise_with` and `supervise_deferred` have a second type parameter,
    so a call that names the first is now `supervise_with::<Worker, _>`.
- **Breaking:** `SupervisionStrategy` has no `Default`.
- **Breaking:** `ActorHandle::supervise` is `start_child`, because the child it
  starts is never restarted.
- **Breaking:** an `ActorHandle` is one pointer to a record that its clones
  share. Cloning one allocates nothing and storing one takes a word, down
  from 80 bytes plus a copy of the broker's handle. The public `broker`
  field is now the method `broker()`, which returns `Option<&BrokerRef>`.
- **Breaking:** `ActorConfig::with_restart_limiter` takes anything that
  converts into an `Arc<RestartLimiterConfig>`, so that many children can
  share one, and is no longer a `const fn`. A `RestartLimiterConfig` still
  works as it is.
- On a 64-bit machine a message of up to sixteen bytes travels inside its
  queue slot, without an allocation of its own. Broadcasts go straight to
  the inboxes of the subscribers and wait only for full ones.
- The scheduler gives storage back after a burst of tasks.
- An actor without children keeps no supervision record and no tracker for
  their starts. A supervisor keeps restart history for a child only once
  it has some, and a status channel only while somebody holds its
  `SupervisedChild`. A cancellation token with one waiter needs no extra
  allocation.
- The task of an actor keeps no room for what it rarely does: flushing
  read-only work, handling an error, and shutting down. A mailbox starts
  with room for one message. Together with the other changes here, an
  actor with a small model takes about half the memory it did.
- On a target without threads, `runtime::Builder::build` starts no
  workers and `spawn_blocking` runs on the driving thread. Both used to
  fail. Native targets behave as before.
- Managed actors read `Instant` through `acton_reactive::runtime::time`.
  It is still `std::time::Instant` unless `web` is enabled on
  `wasm32-unknown-unknown`.

### Fixed

- A supervisor that stops itself under `Escalation::StopSupervisor` is started
  again by its own supervisor, as `Permanent` and `Transient` promise. It used
  to report `TerminationReason::ParentShutdown`, which no policy restarts.
  **Breaking:** it now reports the new `TerminationReason::Escalated`, which a
  `match` over every reason has to name.
- A supervisor keeps nothing of a child that was released or retired. It used
  to hold a slot, a status channel and the blueprint of each one for as long
  as it ran.

### Removed

- **Breaking:** the public `parent` field of `ActorHandle`. The runtime
  never set it, so it was always `None`. Ask the actor itself with
  `ManagedActor::parent`.

## [11.1.0] - 2026-12-21

Use `acton-core` 11.1 on the device. On the host, enable
`distributed,portable` for device calls or `ordered,portable` for
replicated replies. See the [upgrade guide](https://govcraft.github.io/acton-reactive/docs/reference/migration-guide).

### Added

- A device can use one typed `ActorRef` to call a local mailbox or an
  operation granted by `DeviceGateway`. Requests and replies larger than
  one frame transfer in bounded fragments.
- `acton-core` adds allocation-free checkpoints and outboxes over a
  two-bank flash interface. `DurableRef` retains pending commands and
  their replies until the caller acknowledges them.
- Ordered actors can grant a device a consistent caller identity across
  trusted gateways with `ReplicaConfig::allow_device`. A request retried
  after a primary change can recover the committed reply.
- `DurableClient::address` returns the canonical URI shared by the voters.

### Changed

- The ESP32 monitor can evaluate its alarm on the board and on the gateway.
  Upgrade the sample firmware and gateway together. The monitor reserves
  alias 254 for readings and records where each check ran in the CSV.
- Existing journals keep their identity when no device grants are
  configured. For a new group with grants, configure the same device
  scopes and gateways on every voter before initializing storage.

## [11.0.0] - 2026-12-21

[Upgrade from Acton 10](https://govcraft.github.io/acton-reactive/docs/reference/migration-guide)
for the scheduler, test harness and IPC changes.

### Breaking changes

- Acton schedules managed actors, timers, supervision and IPC tasks.
  `#[acton_main]` and `#[acton_test]` create Acton runtimes. Replace imports
  of the Tokio re-export with `acton_reactive::runtime` or import Tokio
  directly in applications that need it. The test harness also exposes
  `acton_test::runtime`.
- Both entry macros reject unknown or repeated options, zero workers and
  `worker_threads` with `flavor = "current_thread"`. The test macro needs
  `acton_test` as a dev dependency. Use `async fn` and return `()` or
  another type that implements `std::process::Termination`.
- The runtime types exposed by task tracking, scheduled sends, cancellation
  and channels now come from Acton. Implementations of
  `ActorHandleInterface::tracker` must return `runtime::task::TaskTracker`.
  IPC uses `async-io` sockets and
  `futures-io` traits. Applications working directly with sockets should
  use `acton_reactive::ipc::transport`.
- Managed identities use `acton-ern` 4 and MTI 2. Update direct dependencies
  when passing these types across crate boundaries.

### Added

- `acton-executor` provides a standalone future scheduler. The default
  build supports borrowed tasks, cooperative polling and wake notifications
  without `std` or a heap. Its `std` feature adds owned tasks, current-thread
  and worker pool runtimes, timers, channels and cancellation.
- `acton-core` provides typed portable actors with fixed-capacity mailboxes,
  lifecycle hooks and request/reply. The `alloc` feature adds owned handles
  and reply slots. This is a new API for users of the historical 5.x crate.
  Enable `portable` on `acton-reactive` for `acton_reactive::portable`.
- `ActorConfig::with_turn_budget` limits consecutive ready turns per actor.
  The default is 64. A suspension restores the budget.
- Applications can opt into the separate `acton-tokio` and `acton-embassy`
  crates to reuse existing I/O drivers or channels.
- Authenticated nodes support pinned peers, introductions, IPv4 multicast
  discovery, authorized agent URI exports, typed messages and replies.
- Ordered actors use Acton consensus, deterministic replay and majority
  recovery. Durable client inboxes and replicated outboxes retain pending
  messages. Mergeable actors accept local writes during partitions.
- `fleet` assigns actors to eligible workers and moves the last committed
  checkpoint. `wasm` also replicates a deployable module.
- Bounded streams and authenticated datagrams support device links. The
  ESP32 monitor demonstrates recovery after a Wi-Fi outage.
- `#[acton_test]` runs each test with two workers by default. The harness
  reports caught task panics unless a test opts into `allow_panics`.
- The Acton 11 skill ships in the crate and as a standalone archive.
- The Criterion suite compares completed workloads against the v10 release.

### Changed

- Runtime clones share the root registry. `actor_count` includes live
  builders and running roots from all clones. Completed roots retire their
  registrations, built-in subscriptions and owned IPC names.
- The hosted scheduler reuses task slots and wakes recently parked workers
  first. A single worker on a multi-CPU host briefly checks for new
  work after a burst of task completions. Bounded mailboxes notify
  waiting producers as capacity opens.
  Managed actors build reply envelopes on demand and share broadcast data.

### Fixed

- A restarted child that stops before its start report reaches the
  supervisor can restart again under its policy.
- Shutdown retires idle actor builders immediately and rejects late
  registration from a suspended startup hook.
- A client can receive the server's admission refusal even if its first
  write races with the server closing the connection.

## [10.0.0] - 2026-09-29

### Changed

- Handler futures and lifecycle-hook futures require `Send + 'static`, without
  the former `Sync` requirement. Handlers can await Send-only I/O and boxed
  futures directly, while `mutate_on` retains its sequential mailbox behavior.
  Handler closures and actor-state bounds are unchanged. Resolves #25.
- **Breaking:** explicitly typed handler functions returning
  `Pin<Box<dyn Future<Output = ()> + Send + Sync>>` must remove `Sync` from their
  return type to match the new callback signature. The same applies to fallible
  handler return types. Inline `Reply::pending` calls normally need no changes.

### Added

- Independent IPC `admission_timeout_ms`, defaulting to 60,000 milliseconds.
  Policy admission uses this deadline; `read_timeout_ms` applies only to
  established connections without subscriptions. Zero disables only the
  corresponding timeout. Resolves #27.
- **Breaking:** `IpcTimeoutsConfig` has a new public `admission` field. Update
  complete struct literals and exhaustive patterns. Existing TOML files parse
  with the default admission deadline. If an existing deployment customized
  `read_timeout_ms` to control admission, set `admission_timeout_ms` explicitly
  to preserve that admission behavior.

### Fixed

- `ActorRuntime` clones share the root-actor registry. Actors registered through
  any clone, including `actor.runtime()`, are visible to `actor_count()` and
  stopped by `shutdown_all()`. Resolves #24.

Wire formats and default established-connection timeouts remain unchanged.
Publish-only clients that must remain idle indefinitely should configure
`read_timeout_ms = 0`; they can now retain a finite admission deadline.

## [9.4.1] - 2026-09-19

### Fixed

- Re-export `SubscriptionStats` from `acton_reactive::ipc`, so applications can
  name the type returned by `SubscriptionManager::stats()` in function signatures
  and borrowed struct fields. Fixes #22. No runtime or wire-protocol changes.

## [9.4.0] - 2026-09-19

Adds opt-in IPC admission, trusted caller context, authorization, and revocation.

### Added

- `IpcSecurityPolicy` with asynchronous per-connection admission and synchronous
  operation authorization. Applications establish an opaque `IpcIdentity` from
  kernel peer credentials and enforce their own capability rules.
- Additive listener and runtime entry points accepting a policy. Existing
  listener APIs preserve their permissive behavior and existing wire formats.
- `MessageContext::ipc_context()` exposes server-established caller identity
  in typed IPC handlers, including fallible handlers. Client payload fields
  cannot forge the private context wrapper. Ordinary actor sends do not
  implicitly propagate IPC identity.
- Authorization for requests, discovery, exact and pattern subscription
  operations, and each outgoing notification. Cached recipient matches do not
  cache permission decisions. Direct subscription-manager forwarding also
  enforces delivery policy.
- Per-connection revocation removes subscriptions and cached routes, cancels
  socket activity, and skips revoked messages awaiting actor dispatch.
  Already executing handler work and bytes already written cannot be undone.

Admission uses the existing connection read timeout and connection limit.
Applications retain responsibility for live process identity, PID reuse,
capability rules, and inherited sockets. Implements #20 in support of
Govcraft/emergent#24.

## [9.3.0] - 2026-09-19

Adds opt-in prefix subscriptions for IPC broadcasts, with memoized routing.

### Added

- `SubscriptionManager::subscribe_patterns` and `unsubscribe_patterns`, with
  matching methods on `IpcClient`. Patterns use a single terminal wildcard:
  `Order*` matches registered names beginning with `Order`, and `*` matches all
  registered IPC broadcasts. Matching includes names registered later.
- `SubscriptionPattern`, `PatternSubscriptionError`, and separate pattern
  request and response types. Existing exact subscription APIs, public request
  layouts, and literal-name behavior remain compatible.
- Atomic pattern validation, bounded pattern counts and lengths, and request
  rate limiting for the new protocol operations.

### Changed

- IPC routing caches deduplicated recipient sets, including empty matches.
  Repeated broadcasts reuse the cache until subscriptions change. Cache size
  is bounded, and subscription mutations synchronize with forwarding so stale
  routes cannot be published after an unsubscribe or disconnect.
- Overlapping exact and pattern subscriptions produce one notification per
  connection per broadcast. Empty `unsubscribe` clears both kinds of
  subscription; empty `unsubscribe_patterns` clears patterns only.
- Pattern-only clients use the existing subscription idle-timeout policy.
  Push delivery retains its bounded queues and best-effort semantics.

## [9.2.1] - 2026-08-26

Makes cloning an `ActorHandle` cheap. One behaviour follows from it, described
below.

### Changed

- **Cloning an `ActorHandle` no longer deep-copies its children.** The handle
  held its supervised children in a `DashMap` that `#[derive(Clone)]` copied
  entry by entry, and every copied entry was itself a full child handle, so
  cloning a handle cost work proportional to the whole subtree beneath it. A
  service that clones a handle per request — an `AppState` carried through an
  HTTP stack, say — paid that on every request: `<ActorHandle as Clone>::clone`
  plus its drop glue measured ~22% of process CPU in one such service. The map
  now lives behind an `Arc`, so a clone is a reference-count bump. Measured on a
  handle supervising 50 children, clone-and-drop went from ~755,600 ns to
  ~1,060 ns.

- **`children()` and `find_child()` now see children supervised through any
  clone of a handle**, including the handle inside the actor's own task, because
  all clones share one map. Previously each clone accumulated only what was
  supervised through it, which the documentation called out as a local view and
  which cascading shutdown had to work around by taking the union of three
  views. That union stays — the registry still holds children started from a
  blueprint, and children whose start lands late still arrive by their own route
  — but no view is now blind to a sibling clone's work.

  No signature changed, and nothing that appeared in `children()` before is
  missing now: a handle may report children it did not report before. Code that
  relied on one clone's map staying empty is the only code affected.

## [9.2.0] - 2026-08-19

Makes the crate compile off Unix. Nothing behaves differently on Unix.

### Fixed

- **The crate no longer fails to build on non-Unix targets.** `xdg` is declared
  under `[target.'cfg(unix)'.dependencies]`, but `ActonConfig::load` named it
  unconditionally, so `cargo check --target x86_64-pc-windows-msvc` died with
  `cannot find module or crate xdg` before reaching any Acton code. Configuration
  discovery now goes through a single internal module that states the platform
  rule once: the XDG search path under the `acton` prefix on Unix, and
  `%APPDATA%\acton\config.toml` everywhere else.

  Unix resolution is unchanged, including `$XDG_CONFIG_HOME` and the
  `$XDG_CONFIG_DIRS` search path. A configuration directory that cannot be
  determined at all is now distinguished from one that simply holds no file, so
  the former is logged as an error rather than passed off as "using defaults".

### Changed

- **Enabling `ipc` on a non-Unix target now fails with an explanation.** The
  feature is built on Unix domain sockets and never could have worked there; it
  previously produced a wall of unresolved-import errors from the transport
  layer. A `compile_error!` now leads that output and names the fix.

## [9.1.0] - 2026-08-12

Adds scheduled sends. Nothing existing behaves differently.

### Added

- **`ActorHandle::send_after`, `send_at`, and `send_every`: the same message,
  later.** Until now the only way to defer a message was `tokio::spawn` plus
  `tokio::time::sleep`, which produces a task nobody owns — it does not take
  part in shutdown, cannot be cancelled, hides its panics, and can only be
  tested by sleeping in the test and hoping.

  All three return a `ScheduledSend`: cancel it with `cancel()`, ask what
  became of it with `outcome()`, count its deliveries with `deliveries()`.
  Dropping the handle does *not* cancel the schedule, because a
  fire-and-forget deferral is a legitimate thing to want.

  A schedule ends when the target actor's inbox closes, so it cannot outlive
  what it was sending to. That signal is the outbox closing rather than the
  handle's cancellation token, which is an orphan that nothing in the crate
  ever cancels, and the timer runs on a bare task rather than the actor's
  `TaskTracker`, which `stop` waits on — either alternative would have been a
  silent hang.

- **`Cadence`, for repeating sends.** `Cadence::FixedRate` keeps deadlines on
  a grid anchored at the call, so slow sends do not shift the schedule;
  `Cadence::FixedDelay` measures each interval from the end of the previous
  send, so consecutive ticks are always at least one interval apart.

  The first tick lands one whole interval after the call, never immediately,
  following Erlang's `timer:send_interval`.

  **Missed ticks are skipped and coalesced.** A schedule that falls behind
  steps over the deadlines that went by rather than firing them as a burst, so
  at most one tick is ever pending and an actor cannot be flooded by the
  schedule meant to pace it.

- **`Interval`, a repeating period that cannot be zero.** A zero interval is a
  spin loop rather than a schedule, and the fixed-rate arithmetic divides by
  it. `Interval::new`, `from_secs`, and `from_millis` return `Option`;
  `Duration::try_into` yields `ZeroInterval`.

- **`Clock`, `SystemClock`, and `ManualClock`: time as an injectable seam.**
  `handle.with_clock(clock)` returns a handle whose scheduled sends measure
  against `clock`; everything else about it is unchanged.

  `ManualClock` is public rather than a private test fixture, because anyone
  writing an actor with a scheduled send has the same problem the crate does.
  `tokio::time::pause` does not solve it here: it needs the `test-util`
  feature and a current-thread runtime, while `#[acton_test]` builds a
  multi-thread one, and it is process-global.

  `Clock::timer` is deliberately not `async`. It registers the deadline before
  returning, and schedules arm their first timer before spawning anything, so
  a test that arms a schedule and immediately advances the clock is not racing
  the timer task's first poll.

## [9.0.1] - 2026-08-03

A test-harness fix. `acton-reactive` itself is unchanged, so nothing in a
running program behaves differently; only writing tests with `#[acton_test]`
is affected.

### Fixed

- **One test's panic no longer fails its neighbours.** `#[acton_test]`
  installed a process-global panic hook per test, chained onto whatever hook
  was already installed and never restored. Under `cargo test`, where every
  test shares one process across many threads, a panic raised anywhere marked
  *every* test then in flight as panicked, and each failed reporting a
  stranger's message and location. Any suite with a handler that panics on
  purpose was affected, and the failures moved around between runs.

  The hook now records only panics raised on the test's own threads: the
  harness thread running `#[test]`, and the runtime workers, which are named
  `acton-test-<test name>` so they can be recognised.

  This was latent from the time the macro was written and invisible under
  `cargo nextest`, which gives each test its own process and therefore only
  ever one hook.

- **Panic messages built with `format!` are no longer reported as "No error
  message".** The hook read only `&str` payloads, so every `panic!("{}", ..)`
  lost its message and left a bare location behind.

## [9.0.0] - 2026-08-03

This is the first changelog for `acton-reactive`; it covers the 9.0.0 release.

### Added

- **`FlushBroadcasts`, a barrier for broadcasts.** `broadcast` completes when
  the broker has the message, not when subscribers do, so there was previously
  no way to establish that a broadcast had been delivered. Unlike a direct
  message a broadcast cannot answer for itself: the broker hands subscribers the
  payload alone, with no reply address, so there is nothing for a subscriber to
  reply to. The broker is the only participant that can speak for a broadcast.

  `broker.ask(FlushBroadcasts).await` answers `BroadcastsFlushed`, and because
  the broker's inbox is FIFO and its broadcast handler is a mutable one that
  awaits fan-out before dequeuing the next message, the reply cannot arrive
  until every earlier broadcast is sitting in every subscriber's inbox.

  That is delivery, not completion. To know a *particular* subscriber has
  finished handling it, `ask` that subscriber afterwards - the broadcast is
  already ahead of your request in its inbox.

  **Flushing on every `broadcast` was considered and rejected.** Inboxes are
  bounded, so an actor that broadcasts from inside a mutable handler would block
  inline awaiting the broker's acknowledgement while the broker blocked pushing
  into a full inbox, possibly that same actor's. That is a deadlock, and
  broadcasting from a handler is a pattern this project's own examples use.


- **`BrokerRef`, `ParentRef`, and `SystemSignal` are now exported from the
  prelude.** All three were already `pub`, but lived in private modules, so they
  were unnameable from outside the crate even though public API signatures and
  documentation referred to them.

  - `BrokerRef` and `ParentRef` are aliases for `ActorHandle`. They appear in
    the signatures of `ManagedActor::broker`, `ManagedActor::parent`,
    `ActorRuntime::broker`, `Subscriber::get_broker`, and `ActorConfig::new`,
    so naming those types in your own code no longer requires spelling out
    `ActorHandle` and losing the distinction the alias carries.
  - `SystemSignal` is the lifecycle control signal; `SystemSignal::Terminate` is
    what `ActorHandle::stop` and `ActorRuntime::shutdown_all` send. It remains
    `#[non_exhaustive]`, so future signals can be added without a breaking
    change, and callers must include a wildcard arm when matching on it.

  This is additive: no existing signature, name, or behaviour changed.
- **`ActorHandleInterface::ask` and `ask_with_timeout`: request/reply that waits
  for the answer.** `send` returns `()`, so a caller had no way to learn that a
  message had been processed, let alone what it produced. Awaiting a result meant
  hand-rolling a channel per call site or sleeping and hoping.

  ```rust
  let count = handle.ask(GetCount).await?;
  ```

  A message becomes askable by implementing the new `Request` trait, which names
  the reply through an associated `Response` type — so the call needs no turbofish
  and a mismatched pair is a compile error. Handlers are unchanged: they answer
  through the reply envelope exactly as before, and an actor cannot tell an `ask`
  from a `send`. Because an inbox is a FIFO, a completed `ask` also proves every
  message sent to that actor beforehand has been processed.

  **`ask` always finishes**, by two layered mechanisms. It keeps no reply address
  of its own while waiting, so the moment the actor lets go of the request the
  reply channel closes and the call returns in microseconds. A deadline
  (`DEFAULT_ASK_TIMEOUT`, 30s, matching `IpcClient::request`) backstops the cases
  closure cannot see — a wedged actor, a stored-and-forgotten reply envelope, a
  self-inflicted deadlock. Outcomes are reported through the new
  `#[non_exhaustive]` `AskError`:

  - `NoReply` — delivered, but no answer is coming: the handler returned without
    replying (entirely legal), the actor stopped or was restarted with the request
    still in hand, or the handler panicked.
  - `TimedOut { after }` — the actor still holds a live reply address and has not
    answered. Deliberately distinct from `NoReply`.
  - `Undeliverable` — the inbox was already closed, so no handler ran.
  - `Cancelled` — delivery was abandoned during shutdown.
  - `UnexpectedReply` — the handler answered with a type the request does not
    declare, reported rather than mistaken for a lost reply.

  **Do not `ask` from inside a `mutate_on` handler.** Mutable handlers are awaited
  inline on the message loop, so waiting for a reply stops the actor from
  processing the very message that would produce it. This mirrors the restriction
  on `supervise_with`; the method's `# Deadlock` section gives the ways out. The
  deadline turns such a mistake into a prompt error rather than a permanent hang.

  **Scope: one actor, in-process.** `ask` has no meaning over `broadcast`, which
  has no single replier. It addresses only actors in this process; to ask one in
  another process, see `IpcClient::actor` below.

  Purely additive — `send` is untouched, and existing code is unaffected.

- **`IpcClient::actor`: `ask` across the IPC boundary.** The local `ask` routes its
  reply through an in-process channel, so it could not reach another process.
  `client.actor("counter")` names a remote actor and gives back a `RemoteActorRef`
  whose `ask` is deliberately the *same call* as the local one:

  ```rust
  let count: Count = handle.ask(GetCount).await?;                  // local
  let count: Count = client.actor("counter").ask(GetCount).await?; // remote
  ```

  This adds no transport. It is a typed façade over the correlated
  `IpcClient::request_with_timeout` that already existed, plus the judgement about
  what a response means.

  **The bounds differ, and that is the point.** A remote request must be able to
  travel, so it implements the new `RemoteRequest` trait — `Request` plus
  `Serialize`, a `DeserializeOwned` reply, and a `MESSAGE_TYPE` constant naming the
  type as the peer registered it. A message that cannot cross the boundary is a
  **compile error** against a `RemoteActorRef` rather than a call that appears to
  work. Local-only users pay nothing: `ask` on `ActorHandle` is untouched and still
  takes a bare `Request`.

  The wire name is written down rather than derived from `std::any::type_name`,
  which changes when a type moves between modules and cannot describe a peer that
  is a different binary, a different version, or not Rust at all.

  **It cannot hang, by the same two layers as the local `ask`.** The client
  registers its correlation id before writing, so a dropped connection wakes the
  caller at once instead of waiting out the clock; a deadline backstops a peer that
  accepted the request and went quiet. The deadline is stamped on the request as
  well as applied locally, so the peer stops waiting on its actor at the same moment
  rather than holding its response proxy for its own default.

  `AskError` gains two variants (it is `#[non_exhaustive]`, so this is additive),
  drawn on what a caller can act on:

  - `PeerRejected { code, detail }` — the peer refused *before dispatch*: no such
    actor, no such registered message type, busy, rate-limited, shutting down.
    Nothing ran, so a retry is safe. Carries the peer's own code, which is what
    tells a mistyped actor name from an unregistered type.
  - `TransportFailed { detail }` — the connection failed, so whether the request was
    processed is **unknown**. No existing variant could say that: `Undeliverable`
    and `NoReply` both assert something definite.

  Remote failures otherwise reuse the existing vocabulary rather than multiplying
  it. A handler that returns without replying is `NoReply`, exactly as locally. A
  deadline at either end is `TimedOut`. A reply that does not deserialize is
  `UnexpectedReply`, carrying the raw payload — which covers a wrong-typed handler
  reply, a reply type the peer never registered, and version skew between peers,
  because all three mean the one actionable thing: the answer is not the answer this
  request declares.

  **Scope: one actor, named by the string it was `ipc_expose`d under.** `ask` has no
  meaning over `broadcast` remotely for the same reason it has none locally — a
  broadcast has no single replier.

  Purely additive.

- **`ActorConfig::with_escalation`, which makes `Escalation` reachable.**
  `Escalation` shipped in 8.2.0 public, documented, and exported from the
  prelude, with nothing in the crate reading it and no way to set it. It now
  decides what a supervisor does once restarting a child has stopped working:

  - `Escalation::NotifyParent` (the default) logs the failure, sends a
    `SupervisionEscalated` to the supervisor's own parent if it has one, leaves
    the child stopped, and keeps the supervisor running. A supervisor at the top
    of a tree has nobody to tell, which is not a failure.
  - `Escalation::StopSupervisor` stops the supervisor itself, cascading to its
    remaining children — the Erlang/OTP behaviour. Its parent learns through the
    ordinary `ChildTerminated` every stopping actor sends, so the failure is not
    reported twice.

  Like `with_supervision_strategy`, this is the **supervisor's** setting rather
  than the child's, and it only applies to children the supervisor holds a
  blueprint for: a child adopted through the legacy `supervise()` path is never
  restarted, so it never exhausts an allowance and never escalates.

  Behaviour is unchanged for anyone who does not call it. The default is what
  the engine already did, plus the notification that was missing.

- **A restarted actor stays reachable over IPC.** `ipc_expose` stores a handle
  by value, so before this an actor exposed under a chosen name became
  unreachable from its first restart onward, and silently: sends landed in a
  mailbox with no reader. Its names now follow it across restarts.

  Names are also dropped when a child reaches a terminal state, and when a
  supervisor takes its children down with it. **Those two sweeps are limited to
  children the supervisor holds a blueprint for**, so a child adopted through
  `supervise()` is unaffected by either.

- **BREAKING: `ActorHandle::unsupervise` now stops the child it releases.**

  It previously retired the supervisor's record and left the actor running,
  which contradicted its own documentation — *"Stops a supervised child and
  removes it from supervision"* — and contradicted its `pub(crate)` sibling
  `ManagedActor::unsupervise`, which did stop the child. The test covering it
  asserted only that the name was freed, so the doc, the sibling and the test
  name all promised a stop that never happened and nothing could tell.

  **Signatures are unchanged, so this is a silent behaviour change rather than
  a compile error** — which is exactly why it ships in a major rather than
  being smoothed over in a minor. **If you relied on the child surviving,
  switch to [`ActorHandle::release`]** (below), which is that behaviour under a
  name that says so.

  Two consequences follow from the child now being stopped:

  - `unsupervise` does not return until the child really has stopped. The
    caller does the stopping, not the supervisor: awaiting a child's shutdown
    on the supervisor's task would stall its message loop for as long as that
    child took.
  - **It drops the child's IPC names** — whichever way that child was
    registered, including through `supervise()`. A name that still resolves to
    a mailbox nobody is reading is the precise failure this area exists to
    prevent: sends succeed and vanish. So the names go with the actor. If you
    exposed a child for IPC and later `unsupervise` it, external callers are
    now told there is no such actor instead of sending into nothing.

  This second point is **the one place the "no shipped program can observe a
  difference" reasoning does not hold**, because `unsupervise` and
  `supervise()` are both shipped APIs. It is stated here rather than folded
  into the restart firewall above, which genuinely does hold.

  [`ActorHandle::release`]: #added

- **Cascading shutdown now reaches every supervised child.** A supervisor keeps
  its own record of the children it supervises, and stops all of them when it
  stops.

  Previously, a child supervised through a **handle clone obtained after the
  parent started** was never stopped when the parent stopped. `ActorHandle`
  stores its children in a map that is deep-copied on clone, so such a child was
  invisible to the parent's own task and simply outlived it.

  **If your program relies on a child supervised that way outliving its parent,
  that child will now be stopped.** Start it as a root actor instead of
  supervising it, if it genuinely should outlive its supervisor.

  There is a second-order consequence worth checking before upgrading, and it
  is narrower than it may look. Children stopped by a cascading shutdown
  terminate with `TerminationReason::Normal`, and `RestartPolicy::Permanent`
  warrants a restart on a normal termination. The framework's own bookkeeping
  suppresses restart decisions during shutdown, but a **hand-rolled
  `ChildTerminated` handler does not**. If you restart children from your own
  handler, check the termination reason, or you may restart children on the way
  down. Children stopped this way now report
  `TerminationReason::ParentShutdown`, which removes the ambiguity for handlers
  that check it.

  This is a hazard in code you already have, not one this release introduces:
  the framework restarts only children registered through APIs that have never
  shipped, so it cannot be competing with your handler over the same child.

- **The IPC listener now tells a refused client why it was refused.** A server
  at its connection limit accepted the socket and then dropped it without a
  word. The client's `connect()` had already succeeded, so the refusal surfaced
  only as `Broken pipe (os error 32)` on the first write — and nothing in that
  points at a connection limit. The listener now writes a typed error before
  closing, and the client reports
  `IpcError::ConnectionLimitReached { limit }`.

  The effective limit is also logged at listener startup, beside the socket
  path, so the ceiling is discoverable before it is reached rather than after.

  **`IpcError` has gained a variant and is now `#[non_exhaustive]`, so a
  downstream `match` that lists every variant will stop compiling.** Add a
  wildcard arm. This is a one-time cost: because the type is now
  `#[non_exhaustive]`, later variants are additive and will not break that
  match again.

  Nothing changes on the wire. `IpcError` is not serialized — a refusal travels
  as an ordinary error response carrying an `error_code` string — so the
  protocol version is unchanged and a client built against 8.x still parses the
  frame.

- **`max_connections` now defaults to 1024, where it previously defaulted to
  100.** One connection per participant, held for that participant's process
  lifetime, is an ordinary topology, and 100 was low enough to be reached in
  normal use. The new figure is sized from the measured per-connection buffer
  reservation of roughly 20 KiB, so a full listener costs about 20 MiB rather
  than the ~2 MiB the old default implied.

  **If you were relying on the old default as a resource ceiling, set
  `limits.max_connections` explicitly.** Nothing else restores 100.

- **`IpcConfig::load()` now prefers a per-application configuration file.** It
  looks for `$XDG_CONFIG_HOME/acton/<app_name>/ipc.toml` first, falls back to
  `$XDG_CONFIG_HOME/acton/ipc.toml`, and logs which of the two it used.
  Previously only the shared path was ever read, while the documentation
  promised the per-application one — so a file placed where the docs said it
  should go produced default settings, with no warning that it had been
  ignored.

  **The shared location still loads, so no action is required and no existing
  configuration stops working.** Move a file to the per-application path only
  if you want that application's settings to stop being shared with every other
  acton IPC server on the machine.

- **`SubscriptionManager::register_connection` takes a third argument**,
  `peer: Option<PeerCredentials>`. **Pass `None` if you do not need the identity
  of the connecting process.**

- **`expose_for_ipc()` now registers the name you chose.** **This is a breaking
  change that costs you nothing to migrate, and it is worth saying why before
  anything else:** the old name contained a `UUIDv7` regenerated on every process
  start, so it was different on every run and no client, config file or script
  could ever have named it. No working program can have depended on the old
  value.

  An actor is now exposed under its own name, and a supervised child under its
  parent's name then its own:

  | Actor | Was | Now |
  |---|---|---|
  | `new_actor_with_name("prices")` | `prices_01kyww2gfb…` | `prices` |
  | child `"alpha"` of `prices` | `prices_01kyww2gfb…` | `prices/alpha` |
  | child `"beta"` of `prices` | `prices_01kyww2gfb…` | `prices/beta` |

  The middle column is not a typo. A supervised child shares its parent's `Ern`
  root and is distinguished only by the part the old derivation discarded, so
  **every child of one parent registered under the same name, and each silently
  replaced the last** — along with the parent itself. Messages addressed to the
  first were delivered to whichever actor registered most recently. That is
  fixed: the retained parts are exactly what tells those actors apart.

  This also makes the documented example true. `expose_for_ipc()` on an actor
  named `prices` really is reachable as `"prices"` now, which is what the docs
  claimed and what every in-tree example had to sidestep by calling
  `ipc_expose` manually.

- **`ActorRuntime::ipc_expose` returns `Result<(), IpcNameInUse>` and no longer
  replaces an existing registration.** **Handle or `expect()` the result at your
  call sites**; that is the whole migration.

  Overwriting silently redirected traffic away from an actor that was already
  serving, and that actor had no way to learn it had been displaced. Refusing
  the second claim confines the problem to the actor that has not started
  serving yet — which is also the one whose caller is positioned to do something
  about it. Release a name with `ipc_hide` if you intend to reuse it.

  `ipc_rebind` still overwrites, deliberately. The two are not inconsistent:
  `ipc_expose` is a caller *claiming* a name, where a second claim is a
  conflict, while `ipc_rebind` is the supervision engine *repointing a name it
  already owns* at a restarted incarnation, where overwriting is the point.

  `expose_for_ipc()` remains infallible and still returns `&mut Self`. A name
  conflict there is reported by logging at `error!` with both actors named; the
  actor still starts, but is not reachable under that name. **If you need to
  handle a conflict in code, call `ipc_expose` and match on the result** —
  making `expose_for_ipc()` fallible would have forced `start()` to return a
  `Result` and broken every actor in every program for a fault confined to IPC.

- **A child built with `create_child` now keeps the name you gave it.** Its
  `Ern` is its parent's with the name appended, `<parent-ern>/<name>`, and the
  same parent and name always produce the same identifier.

  Before this, `create_child` parsed the parent's *display string* back into an
  `Ern` and added the child's `Ern` to the result. Two defects composed there.
  Parsing calls `EntityRoot::new`, which stamps a **fresh `UUIDv7`** on every
  call, so the derivation was neither deterministic nor actually descended from
  the parent. And `Add for Ern` keeps the left root and concatenates parts,
  while `Ern::with_root(name)` puts the name in the *root* with no parts — so
  **the child's name contributed nothing at all**.

  Read together: holding the parsed parent fixed, children named `alpha` and
  `beta` came out **identical**. Siblings differed in practice only because each
  call happened to draw a new random suffix. Sibling collision was avoided by
  accident, not by design — and `ActorHandle: PartialEq` compares `Ern` alone,
  while the supervision registry, the IPC registry, and `unsupervise`/`retire`
  all key on it.

  | Child of `prices` | Was | Now |
  |---|---|---|
  | `create_child("alpha")` | `prices_kywwgfbfehasqebwb` (fresh each call) | `prices_01kyww2gfb…/alpha` |
  | `create_child("beta")` | `prices_kyxtneevfbykdcws` (fresh each call) | `prices_01kyww2gfb…/beta` |

  **Consequence for IPC names:** a `create_child` actor that calls
  `expose_for_ipc()` is now reachable as `prices/alpha` rather than
  `prices_kywwgfbfehasqebwb`. That is the IPC naming change above working
  correctly on a fixed input, not a separate regression — the old name was
  unusable anyway, since it was regenerated on every process start.

- **`ActorConfig::new` no longer takes a parent, and no longer returns a
  `Result`.** It builds root actors only:

  ```rust
  // Was
  ActorConfig::new(id, None, broker)?                          // root
  ActorConfig::new(Ern::with_root(name)?, Some(parent), broker)?  // child

  // Now
  ActorConfig::new(id, broker)                                 // root, infallible
  ActorConfig::for_supervised_child(name, parent, broker)?     // child
  ```

  Downstream code calling the three-argument form will not compile. Migration is
  mechanical: drop the `None` and the `?`/`expect`/`unwrap` for a root; for a
  child, pass the plain name where the `Ern` used to be built and keep the `?`.

  The parent branch was where the defect above lived, so it is deleted rather
  than patched. Taking an `Ern` for what is really a *name* is what let the bug
  hide in plain sight: `Ern::with_root("alpha")` looks like it carries "alpha",
  and it does — in a field `Add` never reads. There is now one way to build a
  child, and it takes a string. The `Result` went with the parent parameter,
  which held its only failure mode.

- **A supervision chain is limited to `MAX_SUPERVISION_DEPTH` (10) levels**, a
  new public constant. `for_supervised_child` and `create_child` check depth
  before building the identifier, so exceeding it reports supervision depth and
  names the child refused, rather than surfacing `acton-ern`'s generic "cannot
  exceed maximum of 10 parts".

  The value is not free to change. `acton-ern` 2 hardcodes the same cap inside
  `Ern::add_part` and exposes no constant, accessor, or `add_part_with_limit` to
  read it from, so **raising this number requires `acton-ern` 3**; raising it
  alone would only move which error you get.
  `a_child_at_the_depth_limit_is_refused_by_name` fails if the two drift apart.

- `ActorHandle::release`, the counterpart to the corrected
  `unsupervise`: it retires the supervisor's record and hands the child back
  **still running**. This is "stop supervising this, but keep it serving" —
  nothing will restart it and nothing will stop it when its former supervisor
  stops, and its IPC names are left alone because it is still there to answer
  them.

  It returns the released child's handle rather than a bare acknowledgement,
  which is what makes it useful: you need a handle to keep talking to a child
  you have just released. **This is the migration path if you relied on the old
  `unsupervise` leaving the child running.**

- `SupervisedChild`, a reference to a supervised child that survives its
  restarts. An `ActorHandle` names one incarnation and goes stale when the child
  is restarted; a `SupervisedChild` reads a status channel its supervisor
  publishes to, so `current()`, `status()`, `wait_running()` and
  `wait_generation()` always describe the incarnation that is actually running.
- `SupervisionStatus` and `SupervisionState`, the published view of one child.
- `SupervisionError`, the error type for supervision operations.
- `Escalation`, controlling what a supervisor does once a child exhausts its
  restart allowance.
- `ChildSupervised`, `ChildRestarted` and `SupervisionEscalated` broker events,
  so an unrelated actor can observe supervision without the supervisor knowing.
- `RestartGeneration`, `ChildIndex` and `BackoffDelay` value types.
- `IpcError::ConnectionLimitReached { limit }`, reporting the server's
  configured ceiling to a client it refused.
- `IpcClient::rejection_reason()`, the reason the server refused this
  connection, or `None` for a connection it accepted normally.
- `IpcListenerStats::max_connections()` and `connections_available()`, so an
  embedder can check headroom against the limit rather than discovering it by
  being refused.
- `PeerCredentials`, the kernel-reported identity of the process behind an IPC
  connection, with `SubscriptionManager::peer_credentials()` and `peer_pid()`
  to read it.

  **Prefer `uid()` and `gid()` for access-control decisions.** PIDs are
  recycled, so a check that reads a PID and then acts on it can be defeated by
  the original process exiting between the two steps; the user and group ids
  are fixed for the life of the connection. Treat `pid()` as a diagnostic — it
  is what lets a log line name the process that connected.

- `ConfigSource`, reporting which of the two searched locations supplied the
  loaded IPC configuration.
- `CONNECTION_LIMIT_REACHED_CODE` and `CONNECTION_REJECTED_CORRELATION_ID`, the
  wire constants a non-Rust client needs in order to recognise a
  connection-level refusal.
- `IpcNameInUse`, returned by `ActorRuntime::ipc_expose` when a name is already
  claimed. Carries the contested name and the `Ern` of the actor holding it.

### Changed

- **`ActorRuntime::shutdown_all` now flushes the broker before it signals
  anything.** Broadcasting and then shutting down used to be a race: `Terminate`
  went out to every actor while the broadcast was still in the broker's inbox,
  so subscribers that closed first never saw it. Shutdown now asks the broker to
  [`FlushBroadcasts`] first, which puts `Terminate` behind that work rather than
  ahead of it.

  This flushes the broker; it does not stop it. The broker is still stopped
  last, so it stays available to route what actors emit as they wind down.
  Stopping it first was measured strictly worse.

  Work that has not been *started* by the time you call `shutdown_all` still
  cannot be waited for - there is nothing yet to flush. A `before_stop` hook
  that broadcasts to peers which are also stopping is the main such case, and it
  is the one thing that still needs a barrier of your own.

  The method's rustdoc now states the rest of the contract as well. Within a
  single actor a chain does reach its end, because a handler running before the
  stop signal is dequeued still has an open inbox, so a message it sends to its
  own actor lands and is drained. Root actors are still signalled first and the
  broker stopped last; that order is deliberate and is now documented as such,
  because the broker is the routing fabric for messages still in flight while
  actors wind down, so stopping it first strands them.

- **The framework now restarts supervised children.** A child registered with
  `ActorHandle::supervise_with` or `ManagedActor::supervise_deferred` that
  terminates in a way its `RestartPolicy` warrants a restart from is rebuilt
  from its blueprint, after an exponential backoff, keeping its identifier.
  All three supervision strategies are carried out; see the group-restart entry
  below for `OneForAll` and `RestForOne`.

  **This cannot restart a child in any existing program.** A supervisor can only
  rebuild a child it holds a blueprint for, and blueprints reach the registry
  only through `supervise_with` and `supervise_deferred`, neither of which has
  appeared in a released version. Children adopted through `supervise()` have no
  blueprint, so the decision layer leaves them down — before their restart
  allowance is even consulted — exactly as today. **No program written against a
  released version can have a child restarted twice**, including one that
  hand-rolls restarts from its own `ChildTerminated` handler.

  That guarantee covers **restarts, and the IPC name sweeps that follow a child
  reaching a terminal state or being cascaded down with its supervisor**. It
  does *not* extend to `ActorHandle::unsupervise`, which drops the IPC names of
  any child it stops — see its own entry below.

  That firewall stops applying the moment you migrate a child to
  `supervise_with` or `supervise_deferred`. **When you do, delete your
  hand-rolled restart for that child**, or it will come back twice: once from
  your handler and once from the framework.

  A `ChildTerminated` handler you already have keeps running either way. The
  framework's bookkeeping is additive and does not suppress your handler; it
  only runs first, so a handler that inspects its supervisor sees a settled
  registry rather than a half-updated one.

- **`SupervisionStrategy::OneForAll` and `RestForOne` are now carried out.**
  Previously they were planned correctly and then ignored: the supervisor
  restarted only the child that failed and logged that the rest of the plan was
  not performed.

  A group restart stops the siblings the strategy names in **reverse start
  order**, each one fully down before the one before it is asked, and the whole
  group is down before any of it comes back. The rebuilds are then *requested*
  in start order — but not awaited in that order, because each start runs on its
  own task so that a child's `before_start` cannot stop the supervisor taking
  messages. A child that cannot come up until a sibling is ready should wait for
  it rather than assume start order has done that for it.

  **One backoff is charged for the whole group**, against the child that failed.
  A sibling stopped and rebuilt by a group restart it did not cause spends none
  of its own restart allowance.

  A sibling the supervisor holds no blueprint for is still **stopped** and
  simply never comes back. That is deliberate: the point of `OneForAll` is that
  the children are interdependent, so leaving one running against a freshly
  restarted set would expose exactly the inconsistent state the strategy exists
  to prevent. In practice this only reaches children adopted through the legacy
  `supervise()` path.

  A supervisor that begins shutting down mid-group-restart abandons the group
  rather than driving it, and settles every child left part-way through so that
  nothing waits on an incarnation that will never be built.

- **Fixed: a group plan listed the child that failed among the children to
  stop.** The registry is consulted before the supervisor records the
  termination, so the child that just died still read as running. Harmless while
  group plans were never performed; now it would have sent a stop to a dead
  mailbox and waited for a termination notice that had already been delivered,
  leaving the group incomplete and the failed child down for good.

- **A child that exhausts its restart allowance now reaches a terminal state.**
  Its supervisor gives up, publishes `SupervisionState::Escalated`, and records
  the reason, so `wait_running()` returns instead of waiting forever.

### Undeprecated

- `ActorConfig::with_supervision_strategy` and `ActorConfig::with_restart_limiter`
  no longer carry deprecation notices. They were deprecated because the
  framework never read them and their notices told you to hand-roll a
  `ChildTerminated` handler instead. Both are now read. Leaving the notices in
  place would have had the compiler actively advising users into the
  double-restart described above.

  `with_restart_limiter` is meaningful on a child as well as on a supervisor:
  **a child's own setting wins, and a child that sets none inherits its
  supervisor's.** Each child is held to a limiter of its own, so one child
  failing repeatedly cannot consume a sibling's allowance.

### Clarified

- `ActorHandle::children()` and `find_child()` are documented as what they have
  always been: the local view of what was supervised **through that particular
  handle clone**, holding handles that go stale across a restart. Their
  signatures and behavior are unchanged. Use `SupervisedChild` when you need a
  reference that follows restarts.

### Fixed

- **A graceful stop drains the messages queued behind its signal again.** An
  actor that receives `SystemSignal::Terminate` runs `before_stop`, closes its
  inbox, and then works off the backlog already queued, dispatching each message
  to its handler as normal, before stopping its loop.

  **This restores a written contract rather than introducing a behaviour.** The
  rustdoc on `SystemSignal::Terminate` has said all along that a terminating
  actor should "1. Stop accepting new work. 2. Complete any in-progress tasks.
  … 6. Stop its message processing loop." Since v7.0.0 the loop did 1 and 6 and
  skipped 2. That text is unchanged by this release: it was never wrong, it was
  the specification the code had quietly stopped honouring, and it is true again.

  The drain shipped through v0.6.0 and was lost in `79aeb80c` (released in
  **v7.0.0**, and broken in every release since, up to and including 8.2.0),
  where a `break` was added to the stop-signal arm of the actor's message loop.
  That change was incidental rather than deliberate: the same commit introduced
  a deferred-init `termination_reason` binding, and without the `break` the loop
  fell through to a second assignment of that immutable binding, i.e. E0384. The
  `break` made the new bookkeeping compile and silently narrowed shutdown
  semantics as a side effect. Nothing in the commit concerned shutdown, and the
  CHANGELOG never recorded a change.

  The visible symptom was `examples/basic`, which asserts its actor processed
  both messages of a Ping/Pong exchange. It passed deterministically through
  v0.6.0 and has failed intermittently ever since - 24 of 40 runs on this
  machine - because the `PongMsg` its handler sends races the stop signal and
  usually lands behind it. With the drain restored the same unmodified example
  passes 40 of 40.

  **The drain is bounded and cannot hang.** Closing the inbox first is what
  bounds it: new sends are rejected, so the backlog can only shrink, and a
  handler running during the drain cannot feed the loop more work. This is not a
  "drain until quiescent" that two actors messaging each other could keep alive
  indefinitely.

- **Twenty-six documentation-example tests were never deterministic.** They
  synchronised with `tokio::time::sleep` and so certified patterns that do not
  hold; measured over ten runs of the suite, individual tests failed anywhere
  from one to ten times out of ten, and two failed every single time. Because
  each mirrors a published documentation snippet, the sleeps were not merely
  test noise - they were the pattern being taught.

  All the synchronising sleeps are gone. Request/reply examples use `ask`, whose
  reply is proof the handler ran; because inboxes are FIFO, one `ask` is also
  the barrier for everything sent to that actor beforehand. Broadcast examples
  rely on the `shutdown_all` flush above, or use `FlushBroadcasts` explicitly
  where the broadcast has not been issued yet. The genuinely order-independent
  cases - a stream of replies, an actor still performing async initialization -
  hold the reply envelope and answer when the work is done, so the result does
  not depend on whether the question arrived first.

  Three cases are worth naming, because the fix was not simply "swap the sleep
  for an ask":

  - `test_lightweight_handlers` needs *two* asks. Its handler self-sends
    `ProcessComplete` from a pending future, so a single ask would sit *ahead*
    of that message and observe the unfinished state - the same race behind a
    nicer API. Asking `Process` first, with its reply sent after the self-send,
    puts the second ask strictly behind it.
  - `test_deferred_reply` no longer reads a task id out of an atomic after a
    50 ms guess and feeds it into the next message; the id comes back from the
    ask, and a mismatched id is now caught explicitly instead of silently
    missing the pending-reply map.
  - `test_async_initialization_pattern` cannot be fixed by asking, because an
    `after_start` hook returning `Reply::pending` does **not** hold the actor
    back - its future runs alongside the message loop, so the actor can answer
    while initialization is still going. It holds the reply envelope instead
    and answers when the connection is established.

  Four sleeps remain, all inside handlers, modelling slow work rather than
  guessing at timing: a deliberately slow service in the `ask_with_timeout`
  example, an async database connect, and an async-work demonstration.
  Measured 0 failures in 20 runs of the full suite, against 26 racy tests before.

- **`examples/lifecycles` slept three seconds to outlast a two-second handler.**
  Its `GetItems` handler is a mutable one, so the actor awaits it before taking
  another message and `Terminate` queues behind it regardless. The sleep bought
  nothing and cost three seconds per run.


- **The `broadcast` example no longer races its own shutdown.** It reported the
  final sum from the `Aggregator`'s `before_stop` hook, so the message was
  emitted after shutdown had begun and had to cross the broker a second time to
  reach the `Printer` — which by then could already have closed its inbox. The
  example has never printed the right total in any released version; measured
  here it failed 40 of 40 runs.

  It now closes the pipeline explicitly instead. `main` broadcasts the data and
  then a `Finalize` marker, which the broker's FIFO inbox places behind that
  data at every subscriber; each collector answers with a `Finished` marker, and
  the `Aggregator` reports the total there rather than from `before_stop`. The
  `Printer` counts the markers and answers an `ask`, holding the reply envelope
  if the request arrives before the work is done — which is what makes the
  result independent of arrival order rather than merely likely. Measured 0
  failures in 100 runs.

  **Shutdown ordering is unchanged.** Broker-first was tried and measured
  strictly worse; the broker is live routing fabric during shutdown, not a queue
  to flush.

- **The documentation site taught the pre-9.0.0 framework.** Every page has been
  brought in line with what the crate now does. The corrections that were not
  merely additive:

  - Supervision was documented as something you implement. "Acton does not
    restart actors automatically" was the stated model, with a warning that
    `with_supervision_strategy` and `with_restart_limiter` "record intent only".
    Both pages now describe the restart engine, and say plainly that a
    hand-rolled restart must be deleted when a child is migrated to
    `supervise_with`, or it comes back twice.
  - Eleven code samples used `ActorConfig::new(id, Some(parent), broker)?`,
    which no longer compiles.
  - The cheatsheet listed `handle.ask(msg)` in its *Common Mistakes* table, under
    "Wrong".
  - "Testing Actors" taught **"Allow time for async processing"** as a named best
    practice, with `sleep` in nine samples across the site. That page is now
    built around barriers, and the sleeps in caller position are gone.
  - Pub/sub said broadcasts "might" arrive in different orders. Per subscriber
    they do not: the broker's inbox is FIFO and its broadcast handler awaits
    fan-out. What is unordered is one subscriber against another, which is a
    different claim and now the one being made.
  - `max_connections` still documented its old default of 100, and `ipc.toml`
    was documented as loading from one path when it now searches two.

  New material covers `ask` and `Request`, `FlushBroadcasts`, `SupervisedChild`,
  `Escalation`, group restarts, `release` versus `unsupervise`, `IpcClient::actor`
  and `RemoteRequest`, `PeerCredentials`, and an 8.x to 9.0 migration guide that
  leads with the two silent behaviour changes.

- **Five of the thirteen pages the `docs_examples` tests cite did not exist.**
  Each test names its source as `From: docs/<path>/page.md`, and those markers
  read as proof the published documentation compiles and runs. For five pages'
  worth of tests that guarantee was void, and it failed silently, because nothing
  checked the markers resolved.

  The markers now point at the pages that cover the material, and
  `docs_example_provenance` fails if any marker names a file that is not there.
  This is the reverse of the usual documentation risk: the docs did not drift
  from the tested code, the test drifted from a page that moved.

The remaining entries are example-side fixes. None of them touch the library,
and every one predates this release: they reproduce unchanged on 8.2.0.

- **Service discovery returned nothing in the Python and Node.js client
  libraries.** Both read the discovery result out of the response's `payload`
  field, but a discovery response carries `protocol_version`, `actors` and
  `message_types` at the **top level** of the response object, exactly as
  `IpcDiscoverResponse` documents. Python silently reported no actors and no
  message types; Node.js threw `TypeError: Cannot read properties of undefined`,
  and in both cases the process still exited 0. The Deno client was already
  correct and is unchanged. Both now read the top-level fields and surface a
  failed discovery as an error rather than as an empty result.

- **`examples/ipc_fruit_market/start.sh` and `stop.sh` did not exist**, though
  the example's README and the server's own startup banner both told you to run
  them. They now exist, modelled on the `rgb_keyboard` pair: `start.sh` builds
  the examples and lays the server, display client and keyboard client out in a
  tmux session, and `stop.sh` tears the session down and reaps any stray
  processes.

- **The Python example client waited 3 seconds for push notifications** while
  the server's price ticker publishes every 5, so the subscription demo almost
  always ended by reporting zero notifications received. It now waits 8 seconds,
  matching the Deno client.

- **The `ipc_client_libraries` server never broadcast `StatusChange`**, though it
  defined and registered the type, its README documented it as a push service,
  and all three client libraries subscribe to it. The subscription therefore
  delivered nothing, forever, with no error: the same silent-nothing failure as
  the discovery bug above. The price publisher now emits one on every tick,
  alongside the price, so a subscription is visibly alive within a demo run.

- The `ipc_client_libraries` example and README invoked `npm`; they now use
  `pnpm` throughout, in line with the rest of the project, and the stale
  `package-lock.json` is gone.

- Corrected example READMEs against observed behaviour: the `ipc_multi_service`
  dashboard's socket path (`<app>/ipc.sock`, never `<app>.sock`), the
  `ipc_subscriptions` client's demo count (four, not three; discovery was
  undocumented) and its server trade line (no trade-ID suffix), and the
  `rgb_keyboard` claim of "request-response", which is really fire-and-forget
  with an application-level correlation ID.

[Unreleased]: https://github.com/Govcraft/acton-reactive/compare/acton-reactive-v12.1.0...HEAD
[12.1.0]: https://github.com/Govcraft/acton-reactive/compare/acton-reactive-v12.0.1...acton-reactive-v12.1.0
[12.0.1]: https://github.com/Govcraft/acton-reactive/compare/acton-reactive-v12.0.0...acton-reactive-v12.0.1
[12.0.0]: https://github.com/Govcraft/acton-reactive/compare/acton-reactive-v11.1.0...acton-reactive-v12.0.0
[11.1.0]: https://github.com/Govcraft/acton-reactive/compare/acton-reactive-v11.0.0...acton-reactive-v11.1.0
[11.0.0]: https://github.com/Govcraft/acton-reactive/compare/acton-reactive-v10.0.0...acton-reactive-v11.0.0
