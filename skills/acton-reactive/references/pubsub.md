# Broker and pub/sub

Use the broker when **many** listeners care about a fact and the publisher
should not know who they are. Use a direct `send` when one specific actor
needs the message. Broadcasting to a single known recipient adds a hop and
loses the reply path for nothing.

## Subscribing

Subscribe on the builder when you need initial events. Calling
`handle.subscribe::<M>().await` after startup also sends a subscription to
the broker. It queues the registration and does not replay prior events.

```rust
let mut watcher = app.new_actor::<Watcher>();
watcher.mutate_on::<PriceChanged>(|actor, ctx| {
    actor.model.last = ctx.message().price;
    Reply::ready()
});
watcher.handle().subscribe::<PriceChanged>().await;   // before start
let handle = watcher.start().await;
```

## Broadcasting

```rust
let broker = actor.broker().clone();          // clone before the async block
broker.broadcast(PriceChanged { price }).await;
```

## Ordering: what is and is not guaranteed

The broker handles `BrokerRequest` with `mutate_on` and awaits
fan-out before dequeuing the next broadcast. For a given subscriber,
successful deliveries follow broker dequeue order. Concurrent publishers
can race for mailbox admission. A full subscriber mailbox can delay
subsequent broadcasts.

Subscribers can process the same event at different times. Read-only
handler futures within one subscriber may also finish out of order.

## Knowing a broadcast arrived

The broker forwards the message without the original publisher's
return address. The subscriber cannot use `ctx.reply_envelope()` to
acknowledge it to that publisher. Ask the broker to flush first.

```rust
broker.broadcast(Tick).await;
broker.ask(FlushBroadcasts).await?;      // -> BroadcastsFlushed
```

`FlushBroadcasts` waits for earlier local broker fan-out attempts. To
observe the subscriber's effects, follow it with a query handled by
`mutate_on` on that subscriber. A read-only query may overlap read-only
work. IPC push queues and external recipients require separate checks.

## Design note

Broadcast facts like `OrderPlaced`, `PriceChanged` or `ConfigReloaded`.
Use a direct request when exactly one actor should decide or answer.
Network exports are explicit. They do not federate local brokers.
