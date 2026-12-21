# acton-consensus

Acton uses viewstamped replication to agree on the order of an actor's
commands. A fixed group of three replicas can keep committing after one
crash if the other two can communicate. The protocol assumes that members
follow the protocol and that the host authenticates their messages.

For a managed actor, enable `ordered` on
[acton-reactive](https://crates.io/crates/acton-reactive) and start with
the [failover example](https://github.com/Govcraft/acton-reactive/blob/main/acton-reactive/examples/ordered_failover/main.rs).
Use `acton-consensus` directly to supply your own storage, transport and
clock, or to replay a sequence of inputs in a simulation.

## Propose an operation

```rust
use acton_consensus::{ClusterConfig, Effect, Replica, ReplicaId};

let config = ClusterConfig::new(3, 1, 5).unwrap();
let mut primary = Replica::new(config, ReplicaId(0)).unwrap();
let effects = primary.propose(42_u64).unwrap();

assert!(matches!(effects.as_slice(), [Effect::Broadcast { .. }]));
assert_eq!(primary.op_number(), 1);
assert_eq!(primary.commit_number(), 0);
```

The primary has appended one operation. It needs a majority before the
application may act on that operation. A host runs the following loop.

1. Deliver an authenticated message with `on_message_from`, advance logical
   time with `on_pulse`, or propose a command on the primary.
2. Persist the revised log and replica metadata before sending any replies.
3. Process effects in order. Apply `Committed` operations by absolute
   operation number. Installing a log can replay a committed prefix, so
   restore the snapshot first or deduplicate operations already applied.
4. Store a snapshot durably before trimming its log prefix. Verify incoming
   snapshot bytes before installation. Increment the member's persisted
   generation when restarting it.

Use an odd number of at least three members. The host defines the duration
of each pulse. The same ordered inputs and pulses reproduce the same
protocol decisions.

Licensed under Apache-2.0 or MIT.
