# Distributed supervision and Wasm in Acton 11

Use `fleet` for a stable address whose owner can change machines. It
enables `ordered` and `distributed`. Voters run on Unix and persist the
assignment. A worker runs the handler. A caller needs a grant for actor
operations. Administrators have separate rights to inspect, suspend,
relocate or change code.

| Recovery goal | Start with |
|---|---|
| Restart a local child and keep one export | `Export::supervised` and the local restart policy |
| Commit a deterministic command, reply and outgoing work | [Ordered actors](durability.md) and [transactional delivery](transactions.md) |
| Run native handlers on a different eligible host | `Placement`, `Node::offer` and a checkpoint |
| Carry executable behavior and state to a new worker | `wasm`, `Node::offer_wasm` and a deployed module |

## Define one placement contract

Import `Placement` and `Activation` from `acton_reactive::fleet`.
Use the same canonical URI, contract version, operations, checkpoint
request, voter roster, worker set and grants on every participant. A
change to the contract identifies a different group. Use an odd set of
3 to 31 distinct pinned voters. A worker can also be a voter.

For a counter, define `Add` and `Read` as wire requests with stable names
and a `u64` response. With `uri: AgentUri`, `voters: [PeerId; 3]` and
peer IDs for both workers, the caller and administrator, construct the plan
inside a function returning `Result<Placement, DeliveryError>`.

```rust
Placement::new(uri, "counter.v1", voters)
    .eligible(workers[0])
    .eligible(workers[1])
    .allow(caller)
    .admin(administrator)
    .request::<Add>()?
    .checkpoint(Read)
```

Use `message::<M>()` for a one-way message. The checkpoint request stays
local unless explicitly published. See [node setup](distributed.md) for
connection and authorization requirements.

## Restore native actors

1. Register `worker.offer(&plan, |activation, actor| { ... })?` with a
   typed `&mut ManagedActor<Idle, Counter>`. Set the model from
   `activation.restore::<u64>()?.unwrap_or_default()` and install the
   handlers in the factory. Keep each returned `WorkerHandle` alive.
2. Implement the checkpoint read using `mutate_on` so prior writes finish
   first. Serialized JSON is limited to 6 KiB. Without a checkpoint,
   the next worker starts from the factory's initial state.
3. On each voter, hold the `PlacementHandle` returned by
   `node.create_placement(&plan, path).await?`. Use `resume_placement`
   for the same healthy copy after restart. Use `replace_placement` only
   after fencing a lost copy and confirming a surviving majority.
4. An administrator obtains `admin.deployment(&plan)?`. Observe
   `wait_running(timeout).await?`. Ask through `caller.placed_actor(&plan)?`
   after `wait_available(timeout).await?`. Keep that reference across moves.
5. Use `relocate(peer).await?` and wait for the requested owner. `stop`
   records suspension and `start` permits a new activation. Check phase,
   worker and epoch with `status`.

A successful operation commits its result and checkpoint with a majority.
During a partition, a minority cannot authorize new work. An old handler
can still finish an external effect. Use the activation epoch where the
resource supports fencing, and give retryable mutations idempotency keys.
Treat a lost response as unknown. Out-of-band writes do not automatically
become part of the checkpoint.

## Deploy Wasm behavior

Enable `wasm`. Use `Placement::new(...).wasm()`, the same explicit operation
contracts and worker grants, and `offer_wasm(&plan)`. Keep each offer alive.
Workers need the wire types. Voters persist the deployed digest and module
data. Back up the adjacent `.modules` directory with each journal.

Check a binary locally with `WasmModule::compile(bytes)?`. Pass the previous
state into `module.ask(&request, &state)?` or `module.send(&message, &state)?`.
The initial state is empty. An administrator calls
`deployment.deploy(bytes).await?` and waits for `Running` before calling the
placed actor. An upgrade must read the previous state encoding.

- The guest exports `memory`, `acton_buffer_v1() -> i32` and
  `acton_handle_v1(i32, i32, i32, i32) -> i64`. Each turn starts fresh.
  The 65,536-byte buffer holds the wire name, JSON and state in order.
  Pass operation 0 for send or 1 for ask, then the three byte lengths.
- Return JSON followed by state. A send returns JSON `null`. Pack reply
  length into the low 32 bits and state length into the high 32 bits.
- There are no imports or start functions. Budget 128 KiB of code, 2 MiB
  of memory, 4,096 bytes of state, 2,000,000 fuel per turn, recursion depth
  64 and one table of up to 1,024 elements. A trap discards the proposed
  turn. Handle `DeliveryError::GuestTrap`.

From the Acton workspace, exercise a move after a committed write. The
example installs once, adds 37, loses the first worker and adds 5 on the
second worker to return 42.

```sh
cargo run --locked -p acton-reactive --no-default-features --features wasm --example mobile_counter
cargo nextest run --locked -p acton-reactive --features wasm --test fleet_tests --test wasm_tests
```
