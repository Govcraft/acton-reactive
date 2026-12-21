//! Resolve a public address once, then send through a typed local handle.
//! The AVR variant only checks compact routes assigned by a gateway.

#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

use acton_core::{
    executor::{Scheduler, Task},
    Actor, ActorHandle, Control, Exit, Inbox, Mailbox,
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

fn deliver(handle: &ActorHandle<'_, u8, 1>, inbox: Inbox<'_, u8, 1>, value: u8) -> Option<u8> {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    let mut sensor = Sensor(0);
    {
        let mut worker = pin!(Task::new(inbox.run(&mut sensor)));
        let mut client = pin!(Task::new(handle.send(value)));
        {
            let mut runner = SCHEDULER.try_start().ok()?;
            runner.spawn(worker.as_mut()).ok()?;
            runner.spawn(client.as_mut()).ok()?;
            runner.run().ok()?;
        }
        client.as_mut().take_output()?.ok()?;
        if worker.as_mut().take_output()? != Exit::Drained {
            return None;
        }
    }
    Some(sensor.0)
}

// Example frames for one connection. A gateway assigns an alias and a
// generation at registration. Never send a scheduler slot or a Rust handle.
type Frame = [u8; 4];
const FRAMES: [Frame; 4] = [[7, 1, 0, 21], [7, 1, 0, 99], [8, 2, 0, 88], [7, 2, 0, 34]];

fn resolve_frame([alias, lo, hi, value]: Frame, generation: u16) -> Option<u8> {
    (alias == 7 && u16::from_le_bytes([lo, hi]) == generation).then_some(value)
}

fn compact_routes() -> Option<[u8; 2]> {
    let frames = core::hint::black_box(FRAMES);
    let mailbox = Mailbox::new();
    let (original, inbox) = mailbox.open().ok()?;
    let first = deliver(&original, inbox, resolve_frame(frames[0], 1)?)?;

    let (replacement, inbox) = mailbox.open().ok()?;
    if !original.is_closed()
        || resolve_frame(frames[1], 2).is_some()
        || resolve_frame(frames[2], 2).is_some()
    {
        return None;
    }
    let second = deliver(&replacement, inbox, resolve_frame(frames[3], 2)?)?;
    Some([first, second])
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
