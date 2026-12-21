# Standalone future scheduling

**Release requirement for Acton 11.0.** A release must run independent Rust
futures and portable actors from a synchronous entry point with Acton as
the only scheduler. Passing the Tokio and Embassy integrations alone is
insufficient. Keep these integrations available to applications that already
have a runtime.

The same requirement applies to managed actors. A fresh application that
depends on `acton-reactive` must launch, supervise, schedule messages, ask
for replies and shut down using only Acton's executor. Enabling IPC must
preserve that property. A runtime-specific integration is an explicit
choice by the application.

## Managed execution plan

1. Move the workspace to 11.0.0, use the published `acton-ern` 4 and MTI 2
   together, and keep identity outside scheduling. Changing the public ERN,
   Tokio exports and actor tracking API requires a major release.
2. Keep `Scheduler<N>` and its scoped tasks available without `std`. Add an
   opt-in `std` runtime to `acton-executor`. A builder selects a current-thread
   loop or a worker pool. The owner drives a borrowed root with `block_on`.
   A clonable handle submits owned, dynamically spawned futures. Dropping a
   join handle detaches its task. Explicit abort, panic and runtime shutdown
   must release pending work and resolve joiners. No locks across user code.
3. Support deadlines, cancellation, task tracking, bounded channels, watched
   state and one-time results. Test backpressure, racing notifications,
   completion before registration, cancellation and cleanup of timers.
4. Migrate the managed actor driver, broker, supervision, reply paths,
   scheduled messages, main and test macros. Keep existing delivery order,
   read barriers, independent clocks, shutdown deadlines and restart rules.
   Synchronous launch must keep the broker alive across calls.
5. Drive Unix IPC on Acton with an I/O readiness provider. Verify framing,
   admission, concurrent requests, disconnects, subscriptions and shutdown.
   Keep Tokio and Embassy interoperability in separate adapter crates.
6. Gate release packaging on a standalone consumer and dependency checks.
   Run the workspace feature matrix, lint and package checks, portable
   cross-target builds and simulator examples. Document the v10 migration.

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

## Proposed addressing for exported actors

Use a canonical `agent://` URI to identify an actor across devices. Export
only the actors a peer needs to reach. Local sends and scheduler wakes
should work without a directory, transport or URI parser.

| Value | What it identifies | Where it belongs |
| --- | --- | --- |
| `agent://` URI | An exported identity across restarts and moves | Device or gateway directory |
| ERN | A managed actor in the local hierarchy | Managed runtime |
| Portable `ActorHandle` | One open generation of a typed mailbox | Producer or local route |
| Scheduler slot | A future registered with the current runner | Scheduler internals |

For example, consider
`agent://govcraft.ai/telemetry/temperature/sensor_01h455vb4pex5vsknk084sn02q`.
Compare the normalized trust root, capability path and agent ID together.
Query parameters and fragments do not change the identity. Changing the
trust root or capability path must miss this binding even if the ID matches.
Authorize the request separately.

Where the ID is compatible, reuse its MTI value for the ERN root. Register
the mapping explicitly for child actors and other ERNs. A root ID alone
cannot reconstruct the hierarchy or determine the trust root.

Resolve the URI to a live handle once and send through that handle. If the
actor closes, invalidate the binding and register the replacement explicitly.
On a small link, a gateway can exchange the full address for a short
connection-local route ID and generation. Reject old generations and
discard all routes on reconnect. Never transmit a task slot or a handle.

### What fits on a device

An isolated prototype used the development versions of `agent-uri` 0.7 and
`acton-ern` 4 with MTI 2. The owned and inline URI types agreed on the
canonical address. A host test recovered the same ERN root from either
representation. On an emulated Cortex-M4, `InlineAgentUri` parsed and
compared addresses without an allocator.
One URI occupied 528 bytes and a portable handle occupied 16 bytes.

On a simulated ATmega328P, the full routing test exceeded flash and a
parser-only test exhausted SRAM. A separate one-actor test used a gateway
to resolve the URI. The device checked a route ID and generation before
delivering each reading. It accepted two readings across a mailbox restart
and rejected a delayed frame and an unknown route. That test used 7,908
bytes of flash, 123 bytes of static SRAM and 393 bytes of observed peak stack.
These measurements describe the test programs and can change with the
compiler or parser. Address resolution remains a proposal outside the
scheduler release checks.
