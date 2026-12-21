# Acton test macro

This crate implements `#[acton_test]`. Add `acton_test` as a development
dependency and import `acton_test::prelude::*`. The generated test uses
the harness and runtime provided by that crate.

```rust
use acton_test::prelude::*;

#[acton_test(flavor = "current_thread")]
async fn joins_a_task() {
    let task = runtime::spawn(async { 42 });
    assert_eq!(task.await.unwrap(), 42);
}
```

See [acton_test](https://github.com/Govcraft/acton-reactive/tree/main/acton-test)
for worker counts, panic reporting and examples.

Licensed under Apache-2.0 or MIT.
