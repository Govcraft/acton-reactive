//! Run the portable temperature actors on an Embassy thread executor.
#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

mod model;

#[cfg(target_os = "none")]
use cortex_m as _;
use embassy_executor::Executor;
#[cfg(target_os = "none")]
use semihosting::{println, process};
use static_cell::StaticCell;
#[cfg(not(target_os = "none"))]
use std::process;

#[embassy_executor::task]
async fn application() {
    let tasks = model::prepare().expect("temperature mailboxes available");
    let (report, sensor, monitor) =
        embassy_futures::join::join3(tasks.client, tasks.sensor, tasks.monitor).await;
    let report =
        model::finish(report, sensor, monitor).expect("temperature pipeline exited cleanly");
    assert_eq!(report, model::EXPECTED);
    println!(
        "Acton OK: {} samples, {} alarms, peak {} C",
        report.samples, report.alarms, report.peak.0
    );
    process::exit(0);
}

#[cfg_attr(target_os = "none", cortex_m_rt::entry)]
fn main() -> ! {
    static EXECUTOR: StaticCell<Executor> = StaticCell::new();
    EXECUTOR.init_with(Executor::new).run(|spawner| {
        spawner.spawn(application().expect("one application task"));
    });
}
