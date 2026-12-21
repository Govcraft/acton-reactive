//! Runtime operations without a broker, actor or message envelope.
use super::engine::{mpsc, yield_now, Runtime};
use criterion::{measurement::WallTime, BenchmarkGroup, Throughput};
use std::{hint::black_box, time::Instant};

const BATCH: u64 = 2_048;

pub fn measure(group: &mut BenchmarkGroup<'_, WallTime>, runtime: &Runtime) {
    group.throughput(Throughput::Elements(1));
    group.bench_function("spawn_join", |bench| {
        bench.iter_custom(|n| {
            runtime.block_on(async {
                let start = Instant::now();
                for i in 0..n {
                    let result = runtime.spawn(async move { black_box(i) }).await.unwrap();
                    assert_eq!(result, i);
                }
                start.elapsed()
            })
        });
    });
    group.throughput(Throughput::Elements(BATCH));
    group.bench_function("yield", |bench| {
        bench.iter_custom(|n| {
            runtime.block_on(async {
                runtime
                    .spawn(async move {
                        let start = Instant::now();
                        for _ in 0..n * BATCH {
                            yield_now().await;
                        }
                        start.elapsed()
                    })
                    .await
                    .unwrap()
            })
        });
    });
    group.bench_function("channel", |bench| {
        let (tx, mut rx) = mpsc::channel::<u64>(64);
        let (ack, mut done) = mpsc::channel(1);
        let task = runtime.spawn(async move {
            let mut count = 0;
            while let Some(value) = rx.recv().await {
                count += value;
                if count == BATCH {
                    ack.send(count).await.unwrap();
                    count = 0;
                }
            }
            assert_eq!(count, 0);
        });
        bench.iter_custom(|n| {
            runtime.block_on(async {
                let start = Instant::now();
                for _ in 0..n {
                    for _ in 0..BATCH {
                        tx.send(black_box(1)).await.unwrap();
                    }
                    assert_eq!(done.recv().await, Some(BATCH));
                }
                start.elapsed()
            })
        });
        drop(tx);
        runtime.block_on(task).unwrap();
    });
}
