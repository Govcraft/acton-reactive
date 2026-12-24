//! One process runs one workload on one framework and prints one JSON line.
//! `compare.py` interleaves the processes and summarises them.
//!
//! Usage: `framework-comparison <acton|actix|ractor|kameo> <workload> <workers> <operations>`
//!
//! `workers` 0 puts the driver and every actor on the calling thread.
//! Otherwise actors run on that many threads and the driver has its own.

mod actix_side;
mod acton;
mod common;
mod kameo_side;
mod ractor_side;
mod tokio_side;

use common::Workload;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [framework, workload, workers, ops] = args.as_slice() else {
        eprintln!("usage: framework-comparison <acton|actix|ractor|kameo> <workload> <workers> <operations>");
        std::process::exit(2);
    };
    let workload: Workload = workload.parse().expect("a known workload");
    let workers = workers.parse().expect("a worker count");
    let ops = ops.parse().expect("an operation count");
    let sample = match framework.as_str() {
        "acton" => acton::run(workload, workers, ops),
        "actix" => actix_side::run(workload, workers, ops),
        "ractor" => tokio_side::run::<ractor_side::Ractor>(workload, workers, ops),
        "kameo" => tokio_side::run::<kameo_side::Kameo>(workload, workers, ops),
        other => panic!("unknown framework {other}"),
    };
    println!("{}", sample.json());
}
