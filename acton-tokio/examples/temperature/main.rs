//! Run the same portable actors and request pipeline on Tokio.
#![forbid(unsafe_code)]

mod model;

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let tasks = model::prepare().expect("temperature mailboxes available");
    let (report, sensor, monitor) = tokio::join!(tasks.client, tasks.sensor, tasks.monitor);
    let report =
        model::finish(report, sensor, monitor).expect("temperature pipeline exited cleanly");
    assert_eq!(report, model::EXPECTED);
    println!(
        "Acton OK: {} samples, {} alarms, peak {} C",
        report.samples, report.alarms, report.peak.0
    );
}
