//! Deterministic polls expose delivery boundaries independently of host timing.

use std::cell::RefCell;
use std::future::{pending, ready, Future};
use std::pin::pin;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use acton_core::prelude::*;

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Start,
    Handled(u8),
    Closing,
    Finished(Exit),
}

#[derive(Default)]
struct Recorder(Vec<Step>);

impl Actor for Recorder {
    type Message = u8;

    fn on_start(&mut self) -> impl Future<Output = ()> {
        self.0.push(Step::Start);
        ready(())
    }

    fn handle(&mut self, message: u8) -> impl Future<Output = Control> {
        self.0.push(Step::Handled(message));
        ready(match message {
            0 => Control::Drain,
            255 => Control::Stop,
            _ => Control::Continue,
        })
    }

    fn before_stop(&mut self) -> impl Future<Output = ()> {
        self.0.push(Step::Closing);
        ready(())
    }

    fn after_stop(&mut self, exit: Exit) -> impl Future<Output = ()> {
        self.0.push(Step::Finished(exit));
        ready(())
    }
}

#[derive(Default)]
struct Wakes(AtomicUsize);

impl Wake for Wakes {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[test]
fn drain_rejects_new_work_and_preserves_the_fifo_across_budget_yields() {
    let mailbox = Mailbox::<_, 4>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    for message in [1, 0, 0, 3] {
        handle.try_send(message).unwrap();
    }
    assert_eq!(handle.try_send(9), Err(TrySendError::Full(9)));
    let mut actor = Recorder::default();
    let inbox = inbox.with_turn_budget(TurnBudget::new(2).unwrap());
    let mut cx = Context::from_waker(Waker::noop());
    {
        let mut run = pin!(inbox.run(&mut actor));
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert_eq!(handle.try_send(8), Err(TrySendError::Closed(8)));
        assert!(matches!(mailbox.open(), Err(OpenError::Busy)));
        assert!(run.as_mut().poll(&mut cx).is_pending());
        assert_eq!(run.as_mut().poll(&mut cx), Poll::Ready(Exit::Drained));
    }
    assert_eq!(
        actor.0,
        [
            Step::Start,
            Step::Handled(1),
            Step::Handled(0),
            Step::Closing,
            Step::Handled(0),
            Step::Handled(3),
            Step::Finished(Exit::Drained),
        ]
    );
}

#[test]
fn immediate_stop_overrides_drain_and_discards_the_tail() {
    let mailbox = Mailbox::<_, 3>::default();
    let (handle, inbox) = mailbox.open().unwrap();
    for message in [0, 255, 42] {
        handle.try_send(message).unwrap();
    }
    let mut actor = Recorder::default();
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        pin!(inbox.run(&mut actor)).poll(&mut cx),
        Poll::Ready(Exit::Stopped)
    );
    assert_eq!(
        actor.0,
        [
            Step::Start,
            Step::Handled(0),
            Step::Closing,
            Step::Handled(255),
            Step::Finished(Exit::Stopped),
        ]
    );
    let (new, inbox) = mailbox.open().unwrap();
    assert!(handle.is_closed());
    assert!(!handle.close());
    assert_eq!(handle.try_send(7), Err(TrySendError::Closed(7)));
    drop(handle);
    new.try_send(2).unwrap();
    drop(new);
    let mut actor = Recorder::default();
    assert_eq!(
        pin!(inbox.run(&mut actor)).poll(&mut cx),
        Poll::Ready(Exit::Drained)
    );
    assert_eq!(
        actor.0,
        [
            Step::Start,
            Step::Closing,
            Step::Handled(2),
            Step::Finished(Exit::Drained)
        ]
    );
}

#[test]
fn closing_wakes_all_senders_even_with_more_waiters_than_slots() {
    let mailbox = Mailbox::<_, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    handle.try_send(1).unwrap();
    let mut waiting: Vec<_> = (2_u8..=25)
        .map(|message| {
            let counter = Arc::new(Wakes::default());
            let waker = Waker::from(counter.clone());
            let mut send = Box::pin(handle.send(message));
            assert!(send
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            (message, send, counter)
        })
        .collect();
    // Remove a waiter from the middle of the queue.
    drop(waiting.remove(11));
    assert!(handle.close());
    assert!(!handle.close());
    drop(inbox);
    let (next, _inbox) = mailbox.open().unwrap();
    for (message, mut send, counter) in waiting {
        assert!(counter.0.load(Ordering::Relaxed) > 0);
        assert_eq!(
            send.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Err(SendError(message)))
        );
    }
    assert!(next.try_send(7).is_ok());
}

#[test]
fn final_sender_wakes_an_idle_receiver_and_a_cancelled_sender_leaves_no_mail() {
    let mailbox = Mailbox::<_, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let peer = handle.clone();
    handle.try_send(42).unwrap();
    let counter = Arc::new(Wakes::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    assert!(pin!(peer.send(99)).poll(&mut cx).is_pending());
    let mut actor = Recorder::default();
    {
        let mut task = pin!(inbox.run(&mut actor));
        assert!(task.as_mut().poll(&mut cx).is_pending());
        drop(handle);
        assert!(!peer.is_closed());
        counter.0.store(0, Ordering::Relaxed);
        drop(peer);
        assert!(counter.0.load(Ordering::Relaxed) > 0);
        assert_eq!(task.as_mut().poll(&mut cx), Poll::Ready(Exit::Drained));
    }
    assert_eq!(
        actor.0,
        [
            Step::Start,
            Step::Handled(42),
            Step::Closing,
            Step::Finished(Exit::Drained)
        ]
    );
}

#[test]
fn stop_waits_for_cleanup_and_task_cancellation_releases_the_receiver() {
    struct Paused;
    impl Actor for Paused {
        type Message = ();
        fn handle(&mut self, (): ()) -> impl Future<Output = Control> {
            ready(Control::Continue)
        }
        fn after_stop(&mut self, _: Exit) -> impl Future<Output = ()> {
            pending()
        }
    }

    let storage = Mailbox::<(), 1>::new();
    let (handle, inbox) = storage.open().unwrap();
    let mut stop = pin!(handle.stop());
    let mut cx = Context::from_waker(Waker::noop());
    assert!(stop.as_mut().poll(&mut cx).is_pending());
    {
        let mut actor = Paused;
        let mut task = pin!(inbox.run(&mut actor));
        assert!(task.as_mut().poll(&mut cx).is_pending());
        assert!(matches!(storage.open(), Err(OpenError::Busy)));
        assert!(stop.as_mut().poll(&mut cx).is_pending());
    }
    let (_handle, _inbox) = storage.open().unwrap();
    assert!(stop.as_mut().poll(&mut cx).is_ready());
}

#[test]
fn local_actors_and_move_only_messages_need_no_thread_or_clone_bounds() {
    struct Local(Rc<RefCell<Vec<u8>>>);
    struct MoveOnly(Rc<u8>);
    impl Actor for Local {
        type Message = MoveOnly;
        fn handle(&mut self, message: MoveOnly) -> impl Future<Output = Control> {
            self.0.borrow_mut().push(*message.0);
            ready(Control::Stop)
        }
    }
    let storage = Mailbox::<_, 1>::new();
    let (handle, inbox) = storage.open().unwrap();
    assert!(handle.clone().try_send(MoveOnly(Rc::new(7))).is_ok());
    let mut model = Local(Rc::default());
    let mut cx = Context::from_waker(Waker::noop());
    assert_eq!(
        pin!(inbox.run(&mut model)).poll(&mut cx),
        Poll::Ready(Exit::Stopped)
    );
    assert_eq!(*model.0.borrow(), [7]);
}
