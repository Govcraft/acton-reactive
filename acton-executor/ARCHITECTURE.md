# Acton 11 execution architecture

Acton owns the scheduler on both the managed and portable paths. The
application chooses how much storage and operating system support it can
provide. Both paths share the cooperative actor driver and turn budget.

```mermaid
flowchart TD
    A[Managed application] --> B[acton-reactive]
    B --> C[Hosted runtime]
    B --> D[Actor driver]
    B -. Unix IPC .-> E[async-io socket readiness]
    B -. authenticated network .-> N[Node]
    N -. ordered commits .-> R[acton-consensus]
    N -. offline updates .-> M[Merge journal]
    N -. assigned workers .-> P[Native or Wasm actors]
    N -. device gateway .-> G[acton-core]
    F[Portable application] --> G
    G --> D
    F --> H[Fixed-capacity scheduler]
    F -. optional .-> C
    subgraph acton-executor
      C
      D
      H
    end
    I[acton-tokio] -. optional context .-> C
    I -. optional inbox .-> D
    J[acton-embassy] -. optional inbox .-> D
```

| Application | Entry point | Ownership and progress |
| --- | --- | --- |
| Managed service | `#[acton_main]` and `ActonApp::launch_async()` | The macro owns a worker pool. The actor system owns its broker, root registry and shutdown policy. |
| Single-threaded service | `#[acton_main(flavor = "current_thread")]` | The calling thread polls the root and queued tasks inside `block_on`. |
| Synchronous program | `ActonApp::launch()` and `runtime::block_on` | A shared worker pool keeps the broker and actors alive between calls. |
| Bare metal | `Scheduler<N>`, `Task` and `Mailbox<M, N>` | The application supplies storage, the idle mechanism, I/O and any clock. No heap or OS is required. |
| Existing host | An explicit adapter or a portable actor future | The application owns its host runtime and drivers. |

## Scheduling and shutdown

The [fixed-capacity scheduler](src/scheduler) stores wake signals in static
memory. Its runner borrows pinned futures until completion or cancellation.
Tasks may borrow local data and need not implement `Send`. A retained waker
can cause a spurious poll after slot reuse, but it has no access to a dropped
future. An idle runner can return to the application or wait on a `Parker`.
A parker must latch a wake that races with sleep.

The [hosted scheduler](src/runtime) accepts dynamically submitted `Send`
futures with owned output. A task key combines a reusable slot and a
generation. An old waker or abort handle cannot affect a later occupant.
A worker takes sole ownership of a job for one poll. Wakes during that
poll coalesce. If the job is still pending after a wake, the worker puts
it at the back of the ready queue. Polling,
waking and destruction happen outside the queue lock. A borrowed root may
use local data. The current-thread driver alternates its root with ready work.

Tasks leave the ready queue in FIFO order. A new arrival wakes the
most recently parked worker. If work remains, that worker wakes another
before polling. A task that yields when it is the only ready job can
resume on the active worker without waking a second thread.

A bounded mailbox stores one waiting reader. When the reader frees a
slot it wakes one blocked writer. A cancelled writer passes an unused
notification on to the next waiter. Closing stops admission while
preserving accepted messages for the receiver to drain.

A join handle reports completion, panic or cancellation. Dropping the handle
detaches the task. Dropping the runtime cancels unfinished tasks and stops its
workers. The timer service parks a shared thread until the earliest deadline.
`spawn_blocking` uses a separate pool. Once started, blocking code must return
on its own.

The driver budgets work *within* each poll. A busy actor yields after 64
consecutive ready turns by default. Suspending replenishes its budget.
The driver cannot preempt a blocking handler. Managed actors flush pending
reads at write barriers, preserve FIFO order at shutdown, and coordinate
supervised children through the same actor loop.

Root registration follows the idle builder and then the running task.
When either exits, the registration retires along with its built-in
broker subscriptions and owned IPC names. Runtime clones share a registry.
An application handle can outlive that entry or be dropped while the
actor is still running. Await `stop` to end a temporary actor.

Each shard also owns a branch of the runtime's cancellation tree.
Concurrent builders can attach and detach their tokens on separate
branches. Cancelling one actor leaves its siblings running. Cancelling
the runtime reaches every branch, even after the creating threads exit.

The runtime can return storage after a burst even if a late arrival
stays alive. Retiring a root fills its gap with the last registration
in the same shard and updates that registration's index. When the ready
queue empties after a large burst, the scheduler can move parked jobs
into vacant slots. It updates each ticket under the queue lock so an
existing waker still reaches its job. Running jobs keep their slots.

Call `shutdown_all().await` before dropping the runtime. The runtime
shuts down remote admission, requests a broker flush and asks roots to
stop. Graceful shutdown drains admitted mail before stopping children.
Closing task registration also retires idle builders and prevents a
suspended startup hook from submitting work after shutdown. The broker
stops last. Use an application acknowledgement for downstream effects.

## Integration boundaries

`acton-reactive` requires `std` in every feature configuration. The `portable`
feature exposes `acton-core` to managed applications. Firmware can depend on
`acton-core` directly with default features disabled. The `alloc` feature adds
owned mailboxes and reply slots.

Unix IPC uses `async-io` for readiness and `futures-io` traits for framing.
Acton schedules the reader, writer, listener and session tasks. An admitted
connection becomes active after registration. If the client writer sees a
broken pipe it gives the reader up to 250 ms to deliver a queued refusal.

[acton-tokio](../acton-tokio/README.md) supplies an inbox adapter and a
thread context for applications that need Tokio I/O. [acton-embassy](../acton-embassy/README.md)
supplies a static channel adapter. Neither crate enters the native dependency
graph, including when all features of `acton-reactive` are enabled.

## Addressing exported actors

The [addressed example](../acton-core/examples/addressed/main.rs) shows one
application policy. Public routing and authorization remain application
concerns. No directory lookup occurs in the scheduler or on ordinary sends.

| Value | Lifetime and purpose |
| --- | --- |
| `agent://` URI | Public identity across restarts and moves |
| ERN | Local actor in a hierarchy |
| Portable `ActorHandle` | One open generation of a typed mailbox |
| Scheduler key or slot | One task in a particular scheduler |

The example pairs `agent-uri` 0.7's `InlineAgentUri` with `acton-ern` 4's
borrowed `ErnRef`. Both use MTI 2 and can parse without allocating.
For exported roots it verifies that the two identifiers agree. Children
need explicit mappings. Matching uses the normalized trust root, capability
path and ID together. Query and fragment do not affect identity. Authorize
the request separately and resolve to a live handle. Re-register after
restarting the actor. Never put a handle or task key on the wire.

On a Cortex-M4 the inline URI occupies 528 bytes. On a simulated ATmega328P
the full routing prototype exceeded flash by 4,432 bytes and the parser
alone exhausted SRAM. The AVR example therefore receives compact frames
with a gateway-assigned alias, generation and reading. It rejects a delayed
frame after a mailbox restart and a frame with the wrong alias. These test
frames model one connection. A real transport must invalidate routes on
reconnect and retire an alias before its generation wraps.

## Placement and recovery

A [node](../acton-reactive/src/distributed) accepts typed operations over
authenticated connections. Fixed seeds, peer introductions and multicast
can supply endpoints. The pinned identity, server name, caller grant and
operation contract still control access. A direct managed send confirms
admission. A timeout can leave the operation's result unknown.

- The [ordered protocol](../acton-consensus/src/lib.rs) consumes logical
  ticks and authenticated messages. The host persists updates before
  applying the resulting effects. Application transitions receive recorded
  inputs to make replay independent of a machine's clock and random source.
- The [journal](../acton-reactive/src/durable) supports client queues,
  outgoing commands and destination receipts. Source and destination
  commit separately. Offline merge actors keep a local journal and
  converge by exchanging states.
- [Placement](../acton-reactive/src/distributed/fleet) commits assignments
  and checkpoints through voters. Eligible workers offer a native factory
  or a Wasm host. A replacement restores the latest committed checkpoint.
  A Wasm deployment also carries the binary. External resources need
  their own fencing or idempotency mechanism.
- The [ESP32 monitor](../devices/monitor/README.md) connects a fixed
  scheduler to a managed gateway. It keeps control logic local during
  Wi-Fi loss and replays pending readings when the link recovers.

## Release checks

Run `make check-scheduler` from the workspace root. The target checks
dependency graphs across platforms, runs the scheduler and lifecycle tests,
executes the portable temperature example twice with reused storage, and
builds a fresh application with only `acton-reactive`. That application
launches a supervisor, runs an independent future, schedules a message,
asks for the result and verifies shutdown. It runs with defaults disabled,
with defaults enabled and, on Unix, with IPC and portable actors enabled.

`make prepare-release` adds distributed and host device checks, then
packages the workspace and verifies the embedded skill. Separately,
`make emulate-esp32c6` boots the C6 image. Run the [Criterion comparison](../scripts/criterion/README.md)
on an idle machine to measure completed work against v10.
Run the [heap census](../scripts/heap-census/README.md) separately to
measure allocation traffic, live actors and storage after shutdown.
The [Rust workflow](../.github/workflows/rust.yml) exercises the optional
adapters separately, checks the embedded targets, and runs the temperature
and addressing examples in QEMU and simavr.
