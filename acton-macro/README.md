# Acton macros

Import `acton_reactive::prelude::*` to define managed actors, messages and
the entry point of an Acton application.

```rust
use acton_reactive::prelude::*;

#[acton_actor]
struct Counter { value: u32 }

#[acton_message]
struct Increment;

#[acton_main(flavor = "current_thread")]
async fn main() {
    let mut app = ActonApp::launch_async().await;
    let mut counter = app.new_actor::<Counter>();
    counter.mutate_on_sync::<Increment>(|actor, _| actor.model.value += 1);
    let handle = counter.start().await;
    handle.send(Increment).await;
    app.shutdown_all().await.unwrap();
}
```

`#[acton_main]` starts a worker pool sized to the available parallelism.
Use `worker_threads = 4` to set the pool size. The current-thread flavor
runs the root and all its tasks on a single thread and cannot take a
worker count. The generated entry point uses `::acton_reactive::runtime`.

For tests, import `acton_test::prelude::acton_test` from the `acton_test`
development dependency.

Licensed under Apache-2.0 or MIT.
