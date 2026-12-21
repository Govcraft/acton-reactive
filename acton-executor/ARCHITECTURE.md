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
    F[Portable application] --> G[acton-core]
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
futures with owned output. Each task has a unique key. A worker takes sole
ownership of a job for one poll. Wakes during that poll are coalesced and
the worker queues a pending job at the back of the ready queue. Polling,
waking and destruction happen outside the queue lock. A borrowed root may
use local data. The current-thread driver alternates its root with ready work.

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

Call `shutdown_all().await` before dropping the runtime. The broker flushes
broadcasts first. Root actors stop their children and drain earlier mail.
Closing task registration also retires idle builders and prevents a suspended
startup hook from submitting work after shutdown. The broker stops last.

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

## Release checks

Run `make check-scheduler` from the workspace root. The target checks
dependency graphs across platforms, runs the scheduler and lifecycle tests,
executes the portable temperature example twice with reused storage, and
builds a fresh application with only `acton-reactive`. That application
launches a supervisor, runs an independent future, schedules a message,
asks for the result and verifies shutdown. It runs with defaults disabled,
with defaults enabled and, on Unix, with IPC and portable actors enabled.

`make prepare-release` adds packaging and verification of the workspace.
The [Rust workflow](../.github/workflows/rust.yml) exercises the optional
adapters separately, checks the embedded targets, and runs the temperature
and addressing examples in QEMU and simavr.
