use acton_test::prelude::*;

#[acton_test]
async fn returns_a_result() -> Result<(), runtime::task::JoinError> {
    assert_eq!(runtime::spawn(async { 42 }).await?, 42);
    Ok(())
}

#[acton_test(flavor = "current_thread")]
async fn owns_the_calling_thread() {
    let caller = std::thread::current().id();
    let task = runtime::spawn(async { std::thread::current().id() });
    assert_eq!(task.await.expect("task failed"), caller);
}

#[acton_test(worker_threads = 1)]
#[should_panic(expected = "failure on worker 42")]
async fn reports_a_worker_panic() {
    let value = 42;
    let _result = runtime::spawn(async move { panic!("failure on worker {value}") }).await;
}

#[acton_test(allow_panics)]
async fn can_examine_a_panic() {
    let result = runtime::spawn(async { panic!("expected") }).await;
    assert!(result.expect_err("missing panic").is_panic());
}
