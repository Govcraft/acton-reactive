//! Only this module changes when running the same workloads on v10.

use acton_reactive::runtime::Builder;
pub use acton_reactive::runtime::{mpsc, task::yield_now, Runtime};

pub fn build(workers: usize) -> Runtime {
    if workers == 0 {
        Builder::new_current_thread()
    } else {
        Builder::new_multi_thread().worker_threads(workers)
    }
    .build()
    .expect("start the Acton scheduler")
}
