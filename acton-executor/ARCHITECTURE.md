# Standalone future scheduling

**Release requirement for Acton 10.1.** A release must run independent Rust
futures and portable actors from a synchronous entry point with Acton as
the only scheduler. Passing the Tokio and Embassy integrations alone is
insufficient. Keep these integrations available to applications that already
have a runtime.

## Who does what

- The scheduler chooses a ready task, constructs its polling context, polls
  it once and rotates to the next ready task. A wake during a poll must
  survive that poll. A task that wakes itself repeatedly must give other
  ready tasks a turn.
- The actor driver controls work *within* a poll. Its turn budget prevents
  an actor with a permanently full inbox from monopolizing the scheduler.
  Handlers and other futures must still cooperate by returning from `poll`.
- The application owns the pinned storage for futures and supplies any
  device-specific interrupts, clocks or I/O. The scheduler owns the right
  to poll the registered futures until they finish or are cancelled. Only
  readiness and notification state may be visible to an interrupt or another
  thread. The futures can borrow local state and need not implement `Send`.
- The idle path must distinguish waiting for an event from finishing all work.
  A wake between the last readiness check and sleeping must prevent a missed
  event. No blocking, polling, user callbacks or destruction under a lock.

## Acceptance checks

Run `make check-scheduler` locally. Both `make prepare-release` and the
Makefile publishing targets depend on it. The Rust workflow also runs
the standalone application in QEMU and simavr.

1. Exercise first polls, suspension, wake coalescing, wakes during polling,
   fairness, capacity, completion, cancellation, reuse and idle wakeups.
   A retained waker must never reach a dropped future.
2. Run the temperature client, sensor and monitor as three independently
   woken tasks. Verify a full mailbox, retry, forwarded request, correct
   report and both graceful exits. Run again with the same storage.
3. Verify the scheduler and actor application with default features disabled.
   Check the dependency graph of the application without development
   dependencies. Run on a desktop and an emulated bare-metal device.
4. Exercise the existing Tokio and Embassy paths separately to guard
   compatibility.

## Identity stays outside the scheduler

A task slot only refers to work in this process. A portable actor handle
admits messages to one mailbox instance. A managed actor also has an ERN
for its place in the local hierarchy. None of these should encode a network
location or require a directory lookup for a local wake.

For a future network bridge, a canonical `agent://` URI is a candidate for
the stable identity of an exported actor. A gateway could resolve the URI
to the current node and mailbox binding. A binding would need to expire
on restart or migration so an old route cannot target a replacement actor.
Resolution, transport and authorization belong above the scheduler.
