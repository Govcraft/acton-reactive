//! Resolve a public address once, then send through a typed local handle.
//! The AVR variant only checks compact routes assigned by a gateway.

#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

use acton_core::{
    executor::{Scheduler, Task},
    link::{Binding, Error, Frame, Route, HEADER_LEN},
    Actor, Control, Exit, Inbox, Mailbox,
};
use core::{
    future::{ready, Future},
    pin::pin,
};

#[cfg(not(target_arch = "avr"))]
mod directory;

struct Sensor(u8);

impl Actor for Sensor {
    type Message = u8;

    fn handle(&mut self, value: u8) -> impl Future<Output = Control> {
        self.0 = value;
        ready(Control::Drain)
    }
}

fn receive(inbox: Inbox<'_, u8, 1>) -> Option<u8> {
    static SCHEDULER: Scheduler<1> = Scheduler::new();
    let mut sensor = Sensor(0);
    {
        let mut worker = pin!(Task::new(inbox.run(&mut sensor)));
        {
            let mut runner = SCHEDULER.try_start().ok()?;
            runner.spawn(worker.as_mut()).ok()?;
            runner.run().ok()?;
        }
        if worker.as_mut().take_output()? != Exit::Drained {
            return None;
        }
    }
    Some(sensor.0)
}

// This gateway sends a single-byte telemetry message over a trusted link.
fn admit(
    binding: &Binding<'_, u8, 1>,
    route: Route,
    correlation: u32,
    value: u8,
) -> Result<(), Error> {
    let mut packet = [0; HEADER_LEN + 1];
    Frame::tell(route, correlation, &[value])?.encode(&mut packet)?;
    let incoming = Frame::decode(core::hint::black_box(&packet))?;
    binding.try_send(incoming, |payload| match payload {
        [sample] => Some(*sample),
        _ => None,
    })?;
    Ok(())
}

fn compact_routes() -> Option<[u8; 2]> {
    let mailbox = Mailbox::new();
    let (original, inbox) = mailbox.open().ok()?;
    let route = Route::new(1, 7, 1).ok()?;
    let mut binding = Binding::new(route, original.clone()).ok()?;
    admit(&binding, route, 1, 21).ok()?;
    let first = receive(inbox)?;

    let (replacement, inbox) = mailbox.open().ok()?;
    let next = route.next_generation().ok()?;
    binding.rebind(next, replacement).ok()?;
    let unknown = Route::new(1, 8, 2).ok()?;
    if !original.is_closed()
        || admit(&binding, route, 2, 99) != Err(Error::Stale)
        || admit(&binding, unknown, 3, 88) != Err(Error::Stale)
    {
        return None;
    }
    admit(&binding, next, 4, 34).ok()?;
    Some([first, receive(inbox)?])
}

#[cfg(all(target_os = "none", target_arch = "arm"))]
use cortex_m as _;
#[cfg(all(target_os = "none", target_arch = "arm"))]
use semihosting::{println, process};

#[cfg(not(target_arch = "avr"))]
fn verify() {
    assert_eq!(directory::route_reading(), Some(34));
    assert_eq!(compact_routes(), Some([21, 34]));
    println!("Acton addressing OK: ERN and URI agree, stale handles and routes rejected");
}

#[cfg(not(target_os = "none"))]
fn main() {
    verify();
}

#[test]
fn a_mailbox_restart_requires_a_new_export_and_route_generation() {
    verify();
    verify();
}

#[cfg(all(target_os = "none", target_arch = "arm"))]
#[cortex_m_rt::entry]
fn main() -> ! {
    verify();
    process::exit(0)
}

#[cfg(target_arch = "avr")]
#[path = "../support/uart.rs"]
mod uart;

#[cfg(target_arch = "avr")]
#[avr_device::entry]
fn main() -> ! {
    let serial = uart::open();
    if compact_routes() == Some([21, 34]) {
        uart::write(
            &serial,
            b"Acton routes OK: 21, 34, rejected stale and unknown\r\n",
        );
    } else {
        uart::write(&serial, b"Acton routes FAIL\r\n");
    }
    loop {
        core::hint::spin_loop();
    }
}
