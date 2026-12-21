//! Work that needs only the thread driving the runtime.
//!
//! Each test also runs on a WebAssembly target without threads, where no
//! worker or timer thread can help the caller.
#![cfg(feature = "std")]

use acton_executor::runtime::{
    self, mpsc,
    task::{self, yield_now},
    time::{interval, sleep, timeout, Elapsed},
    Builder, Runtime,
};
use std::{
    future::pending,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn local() -> Runtime {
    Builder::new_current_thread().build().unwrap()
}

#[test]
fn timers_wake_their_tasks_in_deadline_order() {
    let start = Instant::now();
    let order = Arc::new(Mutex::new(Vec::new()));
    let finished = local().block_on(async {
        let tasks: Vec<_> = [30_u64, 10, 20]
            .into_iter()
            .map(|delay| {
                let order = Arc::clone(&order);
                runtime::spawn(async move {
                    sleep(Duration::from_millis(delay)).await;
                    order.lock().unwrap().push(delay);
                    delay
                })
            })
            .collect();
        let mut finished = Vec::new();
        for task in tasks {
            finished.push(task.await.unwrap());
        }
        finished
    });
    assert_eq!(finished, [30, 10, 20]);
    assert_eq!(*order.lock().unwrap(), [10, 20, 30]);
    assert!(start.elapsed() >= Duration::from_millis(30));
}

#[test]
fn a_timeout_expires_while_its_operation_stays_pending() {
    let start = Instant::now();
    let limit = Duration::from_millis(15);
    let result = local().block_on(timeout(limit, pending::<()>()));
    assert_eq!(result, Err(Elapsed));
    assert!(start.elapsed() >= limit);

    let prompt = local().block_on(timeout(Duration::from_secs(60), async { 7 }));
    assert_eq!(prompt, Ok(7));
}

#[test]
fn an_interval_keeps_its_period_between_ticks() {
    let period = Duration::from_millis(5);
    let ticks = local().block_on(async {
        let mut every = interval(period);
        [every.tick().await, every.tick().await, every.tick().await]
    });
    assert_eq!(ticks[1] - ticks[0], period);
    assert_eq!(ticks[2] - ticks[1], period);
    assert!(Instant::now() >= ticks[2]);
}

#[test]
fn a_timer_paces_a_producer_and_its_consumer_keeps_the_order() {
    let received = local().block_on(async {
        let (tx, mut rx) = mpsc::channel(1);
        let producer = runtime::spawn(async move {
            for value in 0..4 {
                sleep(Duration::from_millis(2)).await;
                tx.send(value).await.unwrap();
            }
        });
        let mut received = Vec::new();
        while let Some(value) = rx.recv().await {
            received.push(value);
        }
        producer.await.unwrap();
        received
    });
    assert_eq!(received, [0, 1, 2, 3]);
}

#[test]
fn the_shared_runtime_finishes_tasks_and_timers_inside_block_on() {
    let value = runtime::block_on(async {
        let task = runtime::spawn(async {
            yield_now().await;
            sleep(Duration::from_millis(2)).await;
            40
        });
        task.await.unwrap() + 2
    });
    assert_eq!(value, 42);
}

#[test]
fn a_requested_pool_completes_work_whether_or_not_workers_can_start() {
    let pool = Builder::new_multi_thread()
        .worker_threads(2)
        .build()
        .unwrap();
    let value = pool.block_on(async {
        let task = runtime::spawn(async {
            sleep(Duration::from_millis(2)).await;
            6
        });
        task.await.unwrap() * 7
    });
    assert_eq!(value, 42);
    assert_eq!(Runtime::new().unwrap().block_on(async { 1 }), 1);
}

#[test]
fn a_blocking_operation_returns_its_value_to_the_caller() {
    let value = local().block_on(async {
        let before = runtime::spawn(async { 1 });
        let blocking = task::spawn_blocking(|| 6 * 7);
        blocking.await.unwrap() + before.await.unwrap()
    });
    assert_eq!(value, 43);
}
