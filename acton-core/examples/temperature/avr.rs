//! Emit the standalone temperature results on the ATmega328P serial port.

#[path = "../support/uart.rs"]
mod uart;

use super::{model::EXPECTED, standalone};
use uart::write;

#[avr_device::entry]
fn main() -> ! {
    let uart = uart::open();
    write(&uart, b"Acton start\r\n");

    // Report only after the independent Acton tasks have finished twice.
    match standalone::exercise_twice() {
        Some(report) if report == EXPECTED => {
            write(&uart, b"Acton OK: ");
            write(&uart, &[b'0' + report.samples]);
            write(&uart, b" samples, ");
            write(&uart, &[b'0' + report.alarms]);
            write(&uart, b" alarms, peak ");
            write(
                &uart,
                &[b'0' + report.peak.0 / 10, b'0' + report.peak.0 % 10],
            );
            write(&uart, b" C\r\n");
        }
        _ => write(&uart, b"Acton FAIL\r\n"),
    }
    loop {
        core::hint::spin_loop();
    }
}
