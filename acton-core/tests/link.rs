//! Wire compatibility, strictly bounded decoding and device route lifetimes.

use core::{
    future::{ready, Future},
    pin::pin,
    task::{Context, Poll, Waker},
};

use acton_core::executor::{Scheduler, Task};
use acton_core::link::{
    frame_len, Binding, Error, Frame, Kind, Route, HEADER_LEN, MAX_FRAME_LEN, MAX_PAYLOAD_LEN,
    VERSION,
};
use acton_core::prelude::*;

const REQUEST: [u8; 16] = [
    1, 2, 2, 7, 0x04, 0x03, 0x02, 0x01, 0x06, 0x05, 0x0a, 0x09, 0x08, 0x07, 21, 34,
];

#[test]
fn version_one_decodes_without_copying_and_encodes_to_a_fixed_vector() {
    let route = Route::new(0x0102_0304, 7, 0x0506).unwrap();
    let request = Frame::request(route, 0x0708_090a, &[21, 34]).unwrap();
    let mut buffer = [0xff; MAX_FRAME_LEN];
    let size = request.encode(&mut buffer).unwrap();
    assert_eq!(buffer[..size], REQUEST);
    assert_eq!(buffer[size], 0xff);
    assert_eq!(frame_len(&buffer[..3]), Ok(size));

    let bytes = REQUEST;
    let decoded = Frame::decode(&bytes).unwrap();
    assert_eq!(decoded, request);
    assert_eq!(decoded.kind(), Kind::Request);
    assert_eq!(decoded.route(), route);
    assert_eq!(decoded.correlation(), 0x0708_090a);
    assert_eq!(decoded.payload().as_ptr(), bytes[HEADER_LEN..].as_ptr());
}

#[test]
fn rejects_truncation_trailing_bytes_oversize_and_short_output() {
    for len in 0..REQUEST.len() {
        assert_eq!(Frame::decode(&REQUEST[..len]), Err(Error::Length));
    }
    let mut packet = REQUEST;
    packet[2] -= 1;
    assert_eq!(Frame::decode(&packet), Err(Error::Length));
    packet[2] = u8::MAX;
    assert_eq!(Frame::decode(&packet), Err(Error::TooLarge));

    let route = Route::new(1, 7, 1).unwrap();
    assert_eq!(
        Frame::tell(route, 1, &[0; MAX_PAYLOAD_LEN + 1]),
        Err(Error::TooLarge)
    );
    let largest = Frame::tell(route, 1, &[0x55; MAX_PAYLOAD_LEN]).unwrap();
    let mut output = [0x77; MAX_FRAME_LEN];
    assert_eq!(largest.encode(&mut output[1..]), Err(Error::Length));
    assert_eq!(output, [0x77; MAX_FRAME_LEN]);
    assert_eq!(largest.encode(&mut output), Ok(MAX_FRAME_LEN));
    assert_eq!(Frame::decode(&output), Ok(largest));
}

#[test]
fn rejects_unrecognized_headers_and_payloads_on_empty_responses() {
    let mut packet = REQUEST;
    packet[0] = VERSION + 1;
    assert_eq!(Frame::decode(&packet), Err(Error::Version));
    packet[0] = VERSION;
    for unknown in [0, 6, 255] {
        packet[1] = unknown;
        assert_eq!(Frame::decode(&packet), Err(Error::Kind));
    }
    for kind in [Kind::Accepted, Kind::Rejected] {
        packet[1] = kind as u8;
        assert_eq!(Frame::decode(&packet), Err(Error::Payload));
    }
    for field in [3..4, 4..8, 8..10, 10..14] {
        let mut invalid = REQUEST;
        invalid[field].fill(0);
        assert_eq!(Frame::decode(&invalid), Err(Error::InvalidId));
    }
}

#[test]
fn response_must_match_operation_route_and_correlation() {
    let request = Frame::decode(&REQUEST).unwrap();
    let reply = request.reply(&[42]).unwrap();
    let id = request.correlation();
    let route = request.route();
    assert!(reply.is_response_to(request));
    assert!(request.reject().unwrap().is_response_to(request));
    assert!(!request.is_response_to(request));
    assert!(!reply.is_response_to(Frame::tell(route, id, &[]).unwrap()));
    assert!(!reply.is_response_to(Frame::request(route, id + 1, &[]).unwrap()));
    for newer in [
        route.next_generation().unwrap(),
        route.next_session(7).unwrap(),
    ] {
        assert!(!reply.is_response_to(Frame::request(newer, id, &[]).unwrap()));
    }
    assert_eq!(reply.reply(&[]), Err(Error::Kind));
    assert_eq!(reply.reject(), Err(Error::Kind));
}

#[test]
fn counters_retire_before_repeating_a_route() {
    let route = Route::new(u32::MAX, u8::MAX, u16::MAX).unwrap();
    assert_eq!(route.next_generation(), Err(Error::Exhausted));
    assert_eq!(route.next_session(7), Err(Error::Exhausted));
    assert_eq!(Frame::request(route, 0, &[]), Err(Error::InvalidId));
    let next = Route::new(7, 3, u16::MAX).unwrap().next_session(9).unwrap();
    assert_eq!((next.session(), next.alias(), next.generation()), (8, 9, 1));
}

struct Read;
impl Request for Read {
    type Response = u16;
}

enum Message {
    Sample(u8),
    Read(Call<'static, Read>),
}

impl From<Call<'static, Read>> for Message {
    fn from(call: Call<'static, Read>) -> Self {
        Self::Read(call)
    }
}

struct Sensor(u16);

impl Actor for Sensor {
    type Message = Message;

    fn handle(&mut self, message: Message) -> impl Future<Output = Control> {
        match message {
            Message::Sample(value) => self.0 = u16::from(value),
            Message::Read(call) => call.responder.reply(self.0).unwrap(),
        }
        ready(Control::Continue)
    }
}

const fn sample(bytes: &[u8]) -> Option<Message> {
    let &[value] = bytes else { return None };
    Some(Message::Sample(value))
}

#[test]
fn one_way_admission_then_typed_request_and_correlated_return() {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    static SLOT: ReplySlot<u16> = ReplySlot::new();
    let mailbox = Mailbox::<Message, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let route = Route::new(3, 7, 1).unwrap();
    let binding = Binding::new(route, handle.clone()).unwrap();
    let tell = Frame::tell(route, 9, &[34]).unwrap();
    assert_eq!(binding.try_send(tell, |_| None), Err(Error::Payload));
    let receipt = binding.try_send(tell, sample).unwrap();
    assert_eq!(receipt.kind(), Kind::Accepted);
    assert!(receipt.is_response_to(tell));
    assert_eq!(binding.try_send(tell, sample), Err(Error::Full));
    assert_eq!(binding.try_send(receipt, sample), Err(Error::Kind));

    let mut sensor = Sensor(0);
    let request = Frame::request(route, 10, &[]).unwrap();
    let mut packet = [0; MAX_FRAME_LEN];
    let n = request.encode(&mut packet).unwrap();
    let mut result = [0; MAX_FRAME_LEN];
    let n = {
        let mut worker = pin!(Task::new(inbox.run(&mut sensor)));
        let mut device = pin!(Task::new(async {
            let incoming = Frame::decode(&packet[..n]).unwrap();
            let value = binding
                .ask_in(incoming, &SLOT, |bytes| bytes.is_empty().then_some(Read))
                .await
                .unwrap();
            handle.close();
            incoming
                .reply(&value.to_le_bytes())
                .unwrap()
                .encode(&mut result)
                .unwrap()
        }));
        {
            let mut runner = SCHEDULER.try_start().unwrap();
            // The request first waits behind the admitted sample in a full mailbox.
            runner.spawn(device.as_mut()).unwrap();
            runner.spawn(worker.as_mut()).unwrap();
            runner.run().unwrap();
        }
        assert_eq!(worker.as_mut().take_output(), Some(Exit::Drained));
        device.as_mut().take_output().unwrap()
    };
    let response = Frame::decode(&result[..n]).unwrap();
    assert!(response.is_response_to(request));
    assert_eq!(response.kind(), Kind::Reply);
    assert_eq!(response.payload(), &34_u16.to_le_bytes());
}

#[test]
fn restarted_actor_cannot_receive_frames_from_earlier_registrations_or_connections() {
    let mailbox = Mailbox::<u8, 1>::new();
    let (original, inbox) = mailbox.open().unwrap();
    let first = Route::new(3, 7, 1).unwrap();
    let tell = |route| Frame::tell(route, 5, &[21]).unwrap();
    let mut binding = Binding::new(first, original.clone()).unwrap();
    drop(inbox);
    let (next, _inbox) = mailbox.open().unwrap();
    let skip = |_: &[u8]| -> Option<u8> { panic!("invalid route reached the decoder") };
    assert_eq!(binding.try_send(tell(first), skip), Err(Error::Closed));
    let second = first.next_generation().unwrap();
    assert_eq!(binding.rebind(second, original), Err(Error::Closed));
    binding.rebind(second, next.clone()).unwrap();
    for wrong in [
        first,
        Route::new(3, 8, 2).unwrap(),
        Route::new(2, 7, 2).unwrap(),
    ] {
        assert_eq!(binding.try_send(tell(wrong), skip), Err(Error::Stale));
        assert_eq!(binding.rebind(wrong, next.clone()), Err(Error::Stale));
    }
    binding.disconnect();
    assert_eq!(binding.try_send(tell(second), skip), Err(Error::Stale));
    assert_eq!(
        binding.rebind(second.next_generation().unwrap(), next.clone()),
        Err(Error::Stale)
    );
    let fresh = first.next_session(7).unwrap();
    binding.rebind(fresh, next).unwrap();
    assert_eq!(binding.route(), fresh);
    assert_eq!(binding.try_send(tell(first), skip), Err(Error::Stale));
    assert!(binding
        .try_send(tell(fresh), |bytes| bytes.first().copied())
        .is_ok());
}

#[test]
fn wrapped_identifiers_cannot_replace_the_current_registration() {
    let mailbox = Mailbox::<u8, 1>::new();
    let (handle, _inbox) = mailbox.open().unwrap();
    let last = Route::new(u32::MAX, 7, u16::MAX).unwrap();
    let mut binding = Binding::new(last, handle.clone()).unwrap();
    for wrapped in [
        Route::new(u32::MAX, 7, 1).unwrap(),
        Route::new(1, 7, u16::MAX).unwrap(),
        Route::new(1, 7, 1).unwrap(),
    ] {
        assert_eq!(binding.rebind(wrapped, handle.clone()), Err(Error::Stale));
    }
    binding.disconnect();
    assert_eq!(
        binding.rebind(Route::new(1, 7, 1).unwrap(), handle),
        Err(Error::Stale)
    );
}

#[test]
fn rejected_and_abandoned_requests_preserve_the_slot_and_report_the_failure() {
    let slot = ReplySlot::new();
    let mailbox = Mailbox::<Call<'_, Read>, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let frame = Frame::decode(&REQUEST).unwrap();
    let binding = Binding::new(frame.route(), handle).unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        pin!(binding.ask_in(frame, &slot, |_| None::<Read>)).poll(&mut cx),
        Poll::Ready(Err(Error::Payload))
    );
    let mut pending = pin!(binding.ask_in(frame, &slot, |_| Some(Read)));
    assert!(pending.as_mut().poll(&mut cx).is_pending());
    assert_eq!(
        pin!(binding.ask_in(frame, &slot, |_| Some(Read))).poll(&mut cx),
        Poll::Ready(Err(Error::Busy))
    );
    drop(inbox);
    assert_eq!(
        pending.as_mut().poll(&mut cx),
        Poll::Ready(Err(Error::NoReply))
    );
    assert_eq!(
        pin!(binding.ask_in(frame, &slot, |_| Some(Read))).poll(&mut cx),
        Poll::Ready(Err(Error::Closed))
    );
}
