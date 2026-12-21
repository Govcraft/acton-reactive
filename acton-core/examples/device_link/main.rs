//! Submit a one-byte sample and receive the running peak over a trusted link.
//! The simulator provisions one session. A real gateway must supply a fresh
//! session after each reset or reconnect.

#![cfg_attr(target_os = "none", no_std, no_main)]
#![forbid(unsafe_code)]

use core::{
    future::{ready, Future},
    pin::pin,
    slice,
};

use acton_core::{
    executor::{Scheduler, Task},
    link::{Binding, Frame, Kind, Route, HEADER_LEN},
    Actor, Call, Control, Mailbox, ReplySlot, Request,
};

const PACKET: usize = HEADER_LEN + 1;

struct Sample(u8);

impl Request for Sample {
    type Response = u8;
}

struct Peak(u8);

impl Actor for Peak {
    type Message = Call<'static, Sample>;

    fn handle(&mut self, call: Self::Message) -> impl Future<Output = Control> {
        self.0 = self.0.max(call.request.0);
        let _ = call.responder.reply(self.0);
        ready(Control::Continue)
    }
}

fn serve(
    route: Route,
    mut read: impl FnMut(&mut [u8; PACKET]) -> bool,
    mut write: impl FnMut(&[u8]),
) {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    static SLOT: ReplySlot<u8> = ReplySlot::new();
    let mail = Mailbox::<_, 1>::new();
    let (handle, inbox) = mail.open().unwrap();
    let mut binding = Binding::new(route, handle).unwrap();
    let mut actor = Peak(0);
    let mut worker = pin!(Task::new(inbox.run(&mut actor)));
    let mut bridge = pin!(Task::new(async {
        let mut packet = [0; PACKET];
        let mut output = [0; PACKET];
        // The gateway waits for the reply before sending another sample.
        // Only read a new record when the actor has no outstanding work.
        while read(&mut packet) {
            let Ok(request) = Frame::decode(&packet) else {
                continue;
            };
            if request.kind() != Kind::Request {
                continue;
            }
            let answer = binding
                .ask_in(request, &SLOT, |bytes| match bytes {
                    [value] => Some(Sample(*value)),
                    _ => None,
                })
                .await;
            let response = answer
                .as_ref()
                .map_or_else(
                    |_| request.reject(),
                    |peak| request.reply(slice::from_ref(peak)),
                )
                .unwrap();
            let n = response.encode(&mut output).unwrap();
            write(&output[..n]);
        }
        binding.disconnect();
    }));
    let mut runner = SCHEDULER.try_start().unwrap();
    runner.spawn(worker.as_mut()).unwrap();
    runner.spawn(bridge.as_mut()).unwrap();
    runner.run().unwrap();
}

#[cfg(not(target_arch = "avr"))]
fn verify() {
    let route = Route::new(2, 7, 2).unwrap();
    let stale = Route::new(1, 7, 2).unwrap();
    let samples = [(route, 21), (stale, 99), (route, 34), (route, 28)];
    let mut incoming = samples.into_iter().zip(1..);
    let mut expected = samples
        .into_iter()
        .zip(1..)
        .zip([Some(21), None, Some(34), Some(34)]);
    serve(
        route,
        |packet| {
            let Some(((target, value), id)) = incoming.next() else {
                return false;
            };
            Frame::request(target, id, &[value])
                .unwrap()
                .encode(packet)
                .unwrap();
            true
        },
        |packet| {
            let (((target, value), id), peak) = expected.next().unwrap();
            let response = Frame::decode(packet).unwrap();
            assert!(response.is_response_to(Frame::request(target, id, &[value]).unwrap()));
            if let Some(peak) = peak {
                assert_eq!(response.kind(), Kind::Reply);
                assert_eq!(response.payload(), [peak]);
            } else {
                assert_eq!(response.kind(), Kind::Rejected);
            }
        },
    );
    assert!(expected.next().is_none());
    println!("Acton device link OK: peak 34, stale session rejected");
}

#[cfg(not(target_os = "none"))]
fn main() {
    verify();
}

#[test]
fn routes_a_correlated_request_to_a_live_actor() {
    verify();
}

#[cfg(all(target_os = "none", target_arch = "arm"))]
use cortex_m as _;
#[cfg(all(target_os = "none", target_arch = "arm"))]
use semihosting::{println, process};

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
    serial
        .ucsr0b()
        .write(|w| w.txen0().set_bit().rxen0().set_bit());
    serve(
        Route::new(2, 7, 2).unwrap(),
        |packet| {
            // USART0 at 9600 baud, 8N1. Request a fixed 15-byte record.
            uart::write(&serial, b"?");
            for byte in packet {
                while serial.ucsr0a().read().rxc0().bit_is_clear() {
                    core::hint::spin_loop();
                }
                *byte = serial.udr0().read().bits();
            }
            true
        },
        |response| uart::write(&serial, response),
    );
    loop {
        core::hint::spin_loop();
    }
}
