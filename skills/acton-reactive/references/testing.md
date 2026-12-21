# Testing actors deterministically

The rule: **never synchronise with `sleep`.** A sleep is slow when it works and
flaky when it does not, and it hides the bug it was added to paper over. Every
sleep has a barrier that replaces it.

```toml
[dependencies]
acton-reactive = "11"
anyhow = "1"

[dev-dependencies]
acton_test = "11"
```

`#[acton_test]` from `acton_test::prelude` drives each test on an
isolated Acton runtime with two workers by default. Select
`#[acton_test(flavor = "current_thread")]` for one driver or use
`#[acton_test(worker_threads = 4)]` for an explicit pool. A test must be
an `async fn`. Return `()` or a type accepted by Rust's test harness,
such as `anyhow::Result<()>`. Run with `cargo nextest run`.

## Using `ask` as a barrier

`ask` resolves on the first reply. A `mutate_on` query runs after earlier
mailbox handlers, including their awaited read-only futures. Have it return
the state you want to verify.

```rust
use acton_reactive::prelude::*;
use acton_test::prelude::acton_test;

#[acton_actor]
struct Counter { value: u32 }
#[acton_message]
struct Increment;
#[acton_message]
struct GetCount;
#[acton_message]
struct Count { value: u32 }
impl Request for GetCount { type Response = Count; }

async fn build_counter(app: &mut ActorRuntime) -> ActorHandle {
    let mut counter = app.new_actor::<Counter>();
    counter.mutate_on_sync::<Increment>(|actor, _| actor.model.value += 1);
    counter.mutate_on::<GetCount>(|actor, ctx| {
        let response = Count { value: actor.model.value };
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(response).await })
    });
    counter.start().await
}

#[acton_test]
async fn increments_are_applied() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let handle = build_counter(&mut app).await;

    handle.send(Increment).await;
    handle.send(Increment).await;

    // Not a sleep: this cannot resolve until both Increments are processed.
    let count = handle.ask(GetCount).await?;
    assert_eq!(count.value, 2);

    app.shutdown_all().await
}
```

If your actor has no natural query message, add one. A test-visible `GetState`
request is cheaper than a flaky suite.

## Where the barrier does not reach

**Fan-out needs one ask per actor.** An `ask` to actor A says nothing about
actor B's inbox. Asking each one is the barrier; asking one and hoping is not.

**Check when the reply is sent.** Either handler can reply before its own
future finishes. Two read-only handlers may overlap. Query through a
mutable handler or wait for an explicit completion message. Detached tasks
need their own completion signal.

**Broadcasts have no reply path to the original publisher.** The
broker can tell you when it has finished earlier local delivery attempts.

```rust
broker.broadcast(PriceChanged { price: 42 }).await;
broker.ask(FlushBroadcasts).await?;        // earlier fan-out attempts finished
let last = subscriber.ask(GetLastPrice).await?;
assert_eq!(last.price, 42);
```

Use a mutable query for the second step. A broker flush alone says nothing
about subscriber processing or IPC delivery.

**Restarts.** `wait_running()` can return the existing incarnation.
Capture the next generation before the trigger. For a `Permanent` child
with a blueprint, a normal stop is sufficient to exercise the engine.

```rust
let previous = child.wait_running().await?;
let target = child.status().generation().next();
previous.stop().await?;
let replacement = runtime::time::timeout(
    std::time::Duration::from_secs(5),
    child.wait_generation(target),
).await??;
assert_eq!(replacement.id(), previous.id());
assert!(child.status().generation() >= target);
```

Bound the wait with a test deadline. The child ID is stable, so checking
it alone cannot establish a restart. With `catch-handler-panics` enabled,
the actor can survive a handler panic. `#[acton_test]` also reports caught
worker panics by default. To test deliberate handler termination, build
without `catch-handler-panics` and use `#[acton_test(allow_panics)]`
only for that case. A panic escaping the test body still fails the test.

## The deferred-reply pattern

When an actor genuinely cannot answer yet, stash the envelope instead of
sleeping the caller:

```rust
#[acton_actor]
struct Connector {
    waiting: Option<OutboundEnvelope>,
    ready: bool,
}

connector.mutate_on::<AreYouReady>(|actor, ctx| {
    if actor.model.ready {
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(Ready).await })
    } else {
        actor.model.waiting = Some(ctx.reply_envelope());
        Reply::ready()          // the caller waits on ask, not on a timer
    }
});
```

Use this when readiness depends on a later message. Keep one envelope per
waiter if several callers can arrive. The runtime already awaits `after_start`
before dispatching any messages, so the hook must return to allow progress.

## Testing timers and recovery

Use a [manual clock](api.md#testing-scheduled-sends) for actor schedules
and a real `runtime::time::timeout` around a test that might stall.
Test a distributed write at the guarantee the policy provides. Reproduce
the same ordered command with the same sequence and recorded input across a
lost reply. Verify an offline merge both before and after reconnect, then
reopen the journal. See [durability](durability.md).

## Verify cleanup, recovery and performance

- In a fresh app, capture `actor_count()`, start a root, query it and
  await its stop from outside. Keep a handle and check the count on a
  runtime clone. Also cover dropping an unstarted builder.
- Test [queued delivery](transactions.md) by losing an acknowledgement
  and reopening the journal. Test [placement](placement.md) by losing a
  worker, observing a new epoch and checking the committed value through
  the original reference.
- In the Acton workspace, `cargo bench --locked -p acton-reactive --bench scheduler`
  measures completed work. Compare against the v10 release on a quiet
  host with `python3 scripts/criterion/compare.py --min-improvement 10`
  to check a 10% median time target. This option flags any slower pair.
  Check the paired range. Use separate per-request traces for tail latency.

## Is the test testing anything?

Assert an observable state change or reply. Verify a test would fail
if the handler stopped running. For example, starting at zero and checking
for two is stronger than asserting that a query returned `Ok`.

Watch for assertions on a state that was never reached, `assert!(result.is_ok())`
where the interesting content is inside `result`, and tests whose only barrier
is `shutdown_all`.
