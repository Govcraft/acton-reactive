//! A serial-only AVR test and a portable Tokio / Embassy temperature demo.
//! See the crate README for the build commands for each host.

#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

mod model;

#[cfg(target_arch = "avr")]
mod avr;

#[cfg(not(target_arch = "avr"))]
use model::{exercise, EXPECTED};

#[cfg(all(target_os = "none", target_arch = "arm"))]
use cortex_m as _;
#[cfg(all(target_os = "none", target_arch = "arm"))]
use semihosting::{println, process};
#[cfg(all(not(target_os = "none"), not(feature = "tokio")))]
use std::process;

#[cfg(not(target_arch = "avr"))]
async fn verify() {
    let report = exercise()
        .await
        .expect("temperature pipeline exited cleanly");
    assert_eq!(report, EXPECTED);
    println!(
        "Acton OK: {} samples, {} alarms, peak {} C",
        report.samples, report.alarms, report.peak.0
    );
}

#[cfg(feature = "tokio")]
#[tokio::main(flavor = "current_thread")]
async fn main() {
    verify().await;
}

#[cfg(all(not(feature = "tokio"), not(target_arch = "avr")))]
#[embassy_executor::task]
async fn application() {
    verify().await;
    process::exit(0);
}

#[cfg(all(not(feature = "tokio"), not(target_arch = "avr")))]
#[cfg_attr(target_os = "none", cortex_m_rt::entry)]
fn main() -> ! {
    use embassy_executor::Executor;
    static EXECUTOR: static_cell::StaticCell<Executor> = static_cell::StaticCell::new();
    EXECUTOR.init_with(Executor::new).run(|spawner| {
        spawner.spawn(application().expect("one application task"));
    });
}
