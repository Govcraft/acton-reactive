# acton_test

Run an async test on its own Acton runtime. The test can return `()` or a
`Result` accepted by Rust's test harness.

```toml
[dev-dependencies]
acton_test = "12"
```

```rust
use acton_test::prelude::*;

#[acton_test]
async fn collects_the_result() -> Result<(), runtime::task::JoinError> {
    let answer = runtime::spawn(async { 42 });
    assert_eq!(answer.await?, 42);
    Ok(())
}
```

The default is two workers. Use `#[acton_test(worker_threads = 4)]` for a
larger pool or `#[acton_test(flavor = "current_thread")]` to run on the
harness thread. Each test receives its own tracing span. The shared panic
hook records failures only for the test driving the affected thread.

Tests that intentionally trigger and inspect a worker panic can use
`#[acton_test(allow_panics)]`. A panic escaping the test body still fails the
test unless it has a matching `#[should_panic]` attribute.

See the [harness tests](tests/harness.rs) for all three configurations.
This crate is licensed under Apache-2.0 or MIT.
