//! Acton v10 exposes Tokio in its prelude.
use acton_reactive::prelude::tokio::runtime::Builder;
pub use acton_reactive::prelude::tokio::{runtime::Runtime, sync::mpsc, task::yield_now};

pub fn build(workers: usize) -> Runtime {
    let mut builder = if workers == 0 {
        Builder::new_current_thread()
    } else {
        let mut pool = Builder::new_multi_thread();
        pool.worker_threads(workers);
        pool
    };
    builder.enable_all().build().expect("start Tokio")
}
