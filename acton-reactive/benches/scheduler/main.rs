//! Complete every operation before counting it. Keep each runtime alive
//! across samples and enter it just once per timed loop.

mod actors;
mod engine;
mod tasks;

use criterion::{criterion_group, criterion_main, Criterion};
use std::time::Duration;

fn compare(criterion: &mut Criterion) {
    let counts = std::env::var("ACTON_BENCH_WORKERS").unwrap_or_else(|_| "0,4".to_owned());
    for count in counts.split(',') {
        let workers: usize = count.parse().expect("worker count");
        let name = if workers == 0 {
            String::from("current")
        } else {
            format!("workers_{workers}")
        };
        let runtime = engine::build(workers);
        let mut group = criterion.benchmark_group(name);
        tasks::measure(&mut group, &runtime);
        actors::measure(&mut group, &runtime);
        group.finish();
    }
}

criterion_group! {
    name = workloads;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3))
        .sample_size(40)
        .nresamples(20_000)
        .without_plots();
    targets = compare
}
criterion_main!(workloads);
