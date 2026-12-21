//! Explicit polling makes the admission and cancellation points deterministic.

use std::future::{pending, ready, Future};
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use acton_core::prelude::*;

#[acton_message]
struct Read(u8);

impl Request for Read {
    type Response = u8;
}

#[derive(Default)]
struct Deferred<'a>(Vec<Call<'a, Read>>);

impl<'a> Actor for Deferred<'a> {
    type Message = Call<'a, Read>;

    fn handle(&mut self, call: Self::Message) -> impl Future<Output = Control> {
        self.0.push(call);
        ready(Control::Continue)
    }
}

#[test]
fn stale_reply_and_stale_drop_cannot_answer_a_new_request() {
    let slot = ReplySlot::new();
    let mailbox = Mailbox::<Call<'_, Read>, 3>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    // Each call is admitted and cancelled before the handler runs.
    for old in [1, 2] {
        assert!(pin!(handle.ask_in(Read(old), &slot))
            .poll(&mut cx)
            .is_pending());
    }
    let mut current = pin!(handle.ask_in(Read(3), &slot));
    assert!(current.as_mut().poll(&mut cx).is_pending());
    assert_eq!(
        pin!(handle.ask_in(Read(4), &slot)).poll(&mut cx),
        Poll::Ready(Err(AskError::Busy))
    );
    handle.close();
    let mut actor = Deferred::default();
    assert_eq!(
        pin!(inbox.run(&mut actor)).poll(&mut cx),
        Poll::Ready(Exit::Drained)
    );
    let mut calls = actor.0.into_iter();
    let first = calls.next().unwrap();
    assert_eq!(first.request.0, 1);
    assert_eq!(first.responder.reply(12), Err(12));
    drop(calls.next().unwrap());
    assert!(current.as_mut().poll(&mut cx).is_pending());
    let active = calls.next().unwrap();
    assert_eq!(active.request.0, 3);
    active.responder.reply(42).unwrap();
    assert_eq!(current.as_mut().poll(&mut cx), Poll::Ready(Ok(42)));
    assert!(calls.next().is_none());
}

#[test]
fn cancellation_before_admission_returns_the_slot_and_removes_the_waiter() {
    let occupied = ReplySlot::default();
    let retry = ReplySlot::new();
    let mailbox = Mailbox::<Call<'_, Read>, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut first = pin!(handle.ask_in(Read(1), &occupied));
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(pin!(handle.ask_in(Read(2), &retry))
        .poll(&mut cx)
        .is_pending());
    let mut third = pin!(handle.ask_in(Read(3), &retry));
    assert!(third.as_mut().poll(&mut cx).is_pending());
    let mut actor = Deferred::default();
    {
        let mut run = pin!(inbox.run(&mut actor));
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert!(third.as_mut().poll(&mut cx).is_pending());
        handle.close();
        assert_eq!(run.as_mut().poll(&mut cx), Poll::Ready(Exit::Drained));
    }
    assert_eq!(
        actor.0.iter().map(|c| c.request.0).collect::<Vec<_>>(),
        [1, 3]
    );
    drop(actor);
    assert_eq!(
        first.as_mut().poll(&mut cx),
        Poll::Ready(Err(AskError::NoReply))
    );
    assert_eq!(
        third.as_mut().poll(&mut cx),
        Poll::Ready(Err(AskError::NoReply))
    );
}

#[test]
fn closing_distinguishes_queued_requests_from_undeliverable_ones() {
    let slot = ReplySlot::new();
    let blocked = ReplySlot::new();
    let mailbox = Mailbox::<Call<'_, Read>, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut cx = Context::from_waker(Waker::noop());
    let mut queued = pin!(handle.ask_in(Read(5), &slot));
    let mut waiting = pin!(handle.ask_in(Read(6), &blocked));
    assert!(queued.as_mut().poll(&mut cx).is_pending());
    assert!(waiting.as_mut().poll(&mut cx).is_pending());
    drop(inbox);
    assert_eq!(
        queued.as_mut().poll(&mut cx),
        Poll::Ready(Err(AskError::NoReply))
    );
    assert_eq!(
        waiting.as_mut().poll(&mut cx),
        Poll::Ready(Err(AskError::Closed))
    );
    assert_eq!(
        pin!(handle.ask_in(Read(7), &blocked)).poll(&mut cx),
        Poll::Ready(Err(AskError::Closed))
    );
}

#[test]
fn cancelling_a_running_handler_releases_its_call_and_the_queued_call() {
    struct Paused;
    impl Actor for Paused {
        type Message = Call<'static, Read>;
        async fn handle(&mut self, call: Self::Message) -> Control {
            pending::<()>().await;
            drop(call);
            Control::Continue
        }
    }
    static FIRST: ReplySlot<u8> = ReplySlot::new();
    static SECOND: ReplySlot<u8> = ReplySlot::new();
    let mailbox = Mailbox::<_, 2>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut first = pin!(handle.ask_in(Read(1), &FIRST));
    let mut second = pin!(handle.ask_in(Read(2), &SECOND));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    {
        let mut actor = Paused;
        let mut run = pin!(inbox.run(&mut actor));
        assert!(run.as_mut().poll(&mut cx).is_pending());
    }
    assert_eq!(
        first.as_mut().poll(&mut cx),
        Poll::Ready(Err(AskError::NoReply))
    );
    assert_eq!(
        second.as_mut().poll(&mut cx),
        Poll::Ready(Err(AskError::NoReply))
    );
    assert!(mailbox.open().is_ok());
}

#[test]
fn cancelling_after_delivery_discards_an_unconsumed_answer() {
    let slot = ReplySlot::new();
    let mailbox = Mailbox::<_, 1>::new();
    let mut cx = Context::from_waker(Waker::noop());
    for n in 1..=2 {
        let (handle, inbox) = mailbox.open().unwrap();
        let mut caller = pin!(handle.ask_in(Read(n), &slot));
        assert!(caller.as_mut().poll(&mut cx).is_pending());
        handle.close();
        let mut actor = Deferred::default();
        assert!(pin!(inbox.run(&mut actor)).poll(&mut cx).is_ready());
        actor.0.pop().unwrap().responder.reply(n).unwrap();
        if n == 2 {
            assert_eq!(caller.as_mut().poll(&mut cx), Poll::Ready(Ok(2)));
        }
    }
}

#[cfg(feature = "alloc")]
#[test]
fn owned_slots_allow_multiple_replies_out_of_order() {
    let (handle, inbox) = channel::<Call<'static, Read>, 2>();
    let mut cx = Context::from_waker(Waker::noop());
    let mut first = pin!(handle.ask(Read(11)));
    let mut second = pin!(handle.ask(Read(22)));
    assert!(first.as_mut().poll(&mut cx).is_pending());
    assert!(second.as_mut().poll(&mut cx).is_pending());
    handle.close();
    let mut actor = Deferred::default();
    assert!(pin!(inbox.run(&mut actor)).poll(&mut cx).is_ready());
    while let Some(call) = actor.0.pop() {
        call.responder.reply(call.request.0).unwrap();
    }
    assert_eq!(first.as_mut().poll(&mut cx), Poll::Ready(Ok(11)));
    assert_eq!(second.as_mut().poll(&mut cx), Poll::Ready(Ok(22)));
}
