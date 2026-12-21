//! Two full executions with three independently scheduled Acton tasks.

#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

#[path = "../temperature/model.rs"]
mod model;
#[path = "../temperature/standalone.rs"]
mod standalone;

#[cfg(target_arch = "avr")]
#[path = "../temperature/avr.rs"]
mod avr;

#[cfg(all(target_os = "none", target_arch = "arm"))]
use cortex_m as _;
#[cfg(all(target_os = "none", target_arch = "arm"))]
use semihosting::{println, process};

#[cfg(not(target_arch = "avr"))]
fn verify() {
    let report = standalone::exercise_twice().expect("each run must drain both mailboxes");
    assert_eq!(report, model::EXPECTED);
    println!(
        "Acton standalone OK: 3 tasks, 2 runs, {} samples, {} alarms, peak {} C",
        report.samples, report.alarms, report.peak.0
    );
}

#[cfg(not(target_os = "none"))]
fn main() {
    verify();
}

#[cfg(all(target_os = "none", target_arch = "arm"))]
#[cortex_m_rt::entry]
fn main() -> ! {
    verify();
    process::exit(0)
}
