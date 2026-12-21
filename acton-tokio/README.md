# acton-tokio

Use Tokio's bounded channels with Acton handlers, or let Acton tasks use
an existing Tokio runtime for I/O and timers. Applications using only the
Acton scheduler and its own channels can omit this crate.

## Run a mailbox on Tokio

Wrap the bounded receiver in [`TokioInbox`]. A closed channel drains its
backlog and returns `None`. An explicit stop returns `Some(result)` and
drops the inbox. Tokio checks `Send + 'static` when spawning a task.

```rust
use acton_executor::{run_mailbox, TurnBudget};
use acton_tokio::TokioInbox;
use core::ops::ControlFlow;
use tokio::sync::mpsc;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let (tx, receiver) = mpsc::channel::<u32>(2);
    let mut sum = 0;
    let actor = tokio::spawn(run_mailbox(
        TokioInbox::new(receiver),
        TurnBudget::default(),
        async move |value| {
            if value == 0 {
                return ControlFlow::Break(sum);
            }
            sum += value;
            ControlFlow::Continue(())
        },
    ));
    for value in [2, 3, 0] {
        tx.send(value).await.unwrap();
    }
    assert_eq!(actor.await.unwrap(), Some(5));
}
```

## Use Tokio I/O in Acton tasks

Pass [`TokioContext`] to Acton's runtime builder. A handle lets the worker
threads and the calling thread use Tokio APIs without starting another
Tokio scheduler. Keep the original Tokio runtime alive and driving its
services until Acton shuts down. The application chooses the Tokio features
and drivers it needs.

```rust
use acton_executor::runtime::{self, Builder};
use acton_tokio::TokioContext;
use std::time::Duration;

let io = tokio::runtime::Builder::new_multi_thread()
    .worker_threads(1)
    .enable_time()
    .build()?;
let acton = Builder::new_current_thread()
    .thread_context(TokioContext::new(io.handle().clone()))
    .build()?;
acton.block_on(async {
    let task = runtime::spawn(async {
        tokio::time::sleep(Duration::from_millis(1)).await;
    });
    task.await.unwrap();
});
# Ok::<(), std::io::Error>(())
```

Create I/O resources inside Acton tasks or inside `Runtime::block_on`'s
async block. Tokio's `spawn` still schedules on Tokio. Use
`acton_executor::runtime::spawn` for work that belongs to Acton.

Run the portable temperature actors on Tokio or try a local socket
exchange between Acton tasks from the workspace root.

```sh
cargo run --locked -p acton-tokio --example temperature_tokio
cargo run --locked -p acton-tokio --example context
```
