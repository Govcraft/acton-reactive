use acton_core::{
    link::{Frame, MAX_FRAME_LEN, Route, datagram::MAX_PACKET_LEN},
    routing::{Error, Exchange},
};
use acton_monitor::{Backlog, Incoming, RadioCalls, Response, Transport};
use std::{
    pin::pin,
    task::{Context, Poll, Waker},
};

#[test]
fn only_the_matching_authenticated_reply_completes_the_flight() {
    let mut cx = Context::from_waker(Waker::noop());
    let mut host = Transport::gateway(&[6; 32]);
    let mut board = Transport::device(&[6; 32]);
    let mut packet = [0; MAX_PACKET_LEN];
    let mut rx = [0; MAX_FRAME_LEN];
    let radio = RadioCalls::default();
    let session = board.connected().unwrap();
    radio.advance(0, Some(session));
    assert_eq!(radio.begin_check(), Some(session));
    let route = Route::new(session, 1, 1).unwrap();
    let request = Frame::request(route, 4, b"check").unwrap();
    let mut port = &radio;
    let size = {
        let mut call = pin!(port.exchange(request, &mut rx));
        assert!(call.as_mut().poll(&mut cx).is_pending());
        let n = radio
            .next_packet(&mut board, &mut packet)
            .unwrap()
            .unwrap()
            .len();
        assert_eq!(
            host.receive_packet(&mut packet[..n]),
            Ok(Incoming::Rpc(request))
        );
        assert!(
            radio
                .next_packet(&mut board, &mut packet)
                .unwrap()
                .is_none()
        );
        let wrong = Frame::request(route, 3, b"old")
            .unwrap()
            .reply(b"old")
            .unwrap();
        assert!(radio.reply(wrong).is_err());
        assert!(call.as_mut().poll(&mut cx).is_pending());
        let response = request.reply(b"answer").unwrap();
        let n = host.seal_rpc(response, &mut packet).unwrap().len();
        let Response::Rpc(reply) = board
            .accept_packet(&mut packet[..n], &mut Backlog::default())
            .unwrap()
        else {
            panic!("misrouted reply");
        };
        radio.reply(reply).unwrap();
        assert!(radio.reply(reply).is_err());
        let Poll::Ready(Ok(size)) = call.as_mut().poll(&mut cx) else {
            panic!("missing answer");
        };
        size
    };
    assert_eq!(
        Frame::decode(&rx[..size]).unwrap(),
        request.reply(b"answer").unwrap()
    );
}

#[test]
fn timeout_disconnect_and_cancellation_release_the_single_packet_slot() {
    let mut cx = Context::from_waker(Waker::noop());
    let mut board = Transport::device(&[7; 32]);
    let mut packet = [0; MAX_PACKET_LEN];
    let mut rx = [0; MAX_FRAME_LEN];
    let radio = RadioCalls::default();
    let mut port = &radio;
    let session = board.connected().unwrap();
    let request = Frame::request(Route::new(session, 1, 1).unwrap(), 1, b"check").unwrap();
    radio.advance(100, Some(session));
    radio.begin_check();
    {
        let mut call = pin!(port.exchange(request, &mut rx));
        assert!(call.as_mut().poll(&mut cx).is_pending());
        let mut other = &radio;
        let mut out = [0; MAX_FRAME_LEN];
        let mut busy = pin!(other.exchange(request, &mut out));
        assert_eq!(busy.as_mut().poll(&mut cx), Poll::Ready(Err(Error::Busy)));
    }
    assert!(
        radio
            .next_packet(&mut board, &mut packet)
            .unwrap()
            .is_none()
    );
    {
        let mut call = pin!(port.exchange(request, &mut rx));
        assert!(call.as_mut().poll(&mut cx).is_pending());
        radio.advance(350, Some(session));
        assert!(
            radio
                .next_packet(&mut board, &mut packet)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            call.as_mut().poll(&mut cx),
            Poll::Ready(Err(Error::Timeout))
        );
    }
    radio.begin_check();
    let mut call = pin!(port.exchange(request, &mut rx));
    assert!(call.as_mut().poll(&mut cx).is_pending());
    radio.advance(360, None);
    assert!(
        radio
            .next_packet(&mut board, &mut packet)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        call.as_mut().poll(&mut cx),
        Poll::Ready(Err(Error::Disconnected))
    );
}
