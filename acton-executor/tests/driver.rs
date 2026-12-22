use std::cell::Cell;
use std::collections::VecDeque;
use std::future::{poll_fn, ready, Future};
use std::ops::ControlFlow;
use std::pin::pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};

use acton_executor::{run, run_mailbox, Driver, Inbox, Turn, TurnBudget};

#[derive(Default)]
struct WakeCount(AtomicUsize);

impl Wake for WakeCount {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Exit {
    Requested,
    Cancelled,
    Disconnected,
}

#[derive(Debug, Eq, PartialEq)]
enum Action {
    Event(Turn<Exit>),
    Flush,
    Close(Exit),
}

#[derive(Default)]
struct Script {
    events: VecDeque<Turn<Exit>>,
    trace: Vec<Action>,
}

impl Driver for Script {
    type Exit = Exit;

    fn turn(&mut self) -> impl Future<Output = Turn<Exit>> {
        let event = self.events.pop_front().expect("unexpected extra receive");
        self.trace.push(Action::Event(event));
        ready(event)
    }

    fn flush(&mut self) -> impl Future<Output = ()> {
        self.trace.push(Action::Flush);
        ready(())
    }

    fn close(&mut self, reason: &Exit) -> impl Future<Output = ()> {
        self.trace.push(Action::Close(*reason));
        ready(())
    }
}

#[test]
fn budgets_are_positive_and_allow_the_full_usize_range() {
    assert_eq!(TurnBudget::new(0), None);
    assert_eq!(TurnBudget::default().get(), 64);
    assert_eq!(TurnBudget::new(usize::MAX).unwrap().get(), usize::MAX);
}

#[test]
fn a_ready_actor_requests_one_wake_per_full_budget() {
    let mut script = Script::default();
    script.events.extend([Turn::Continue; 256]);
    script.events.push_back(Turn::Closed(Exit::Disconnected));
    let counter = Arc::new(WakeCount::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    {
        let mut actor = pin!(run(&mut script, TurnBudget::new(8).unwrap()));
        for count in 1..=32 {
            assert!(actor.as_mut().poll(&mut cx).is_pending());
            assert_eq!(counter.0.load(Ordering::Relaxed), count);
        }
        assert_eq!(
            actor.as_mut().poll(&mut cx),
            Poll::Ready(Exit::Disconnected)
        );
        assert_eq!(counter.0.load(Ordering::Relaxed), 32);
    }
    // A yield by itself must never force deferred reads to run.
    assert_eq!(
        script
            .trace
            .iter()
            .filter(|entry| **entry == Action::Flush)
            .count(),
        1
    );
}

#[test]
fn drain_closes_after_flush_then_finishes_the_backlog_across_yields() {
    let events = [
        Turn::Flush,
        Turn::Drain(Exit::Requested),
        Turn::Continue,
        Turn::Closed(Exit::Disconnected),
    ];
    let mut script = Script {
        events: events.into(),
        ..Script::default()
    };
    {
        let mut actor = pin!(run(&mut script, TurnBudget::new(1).unwrap()));
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..3 {
            assert!(actor.as_mut().poll(&mut cx).is_pending());
        }
        assert_eq!(actor.as_mut().poll(&mut cx), Poll::Ready(Exit::Requested));
    }
    assert_eq!(
        script.trace,
        [
            Action::Event(events[0]),
            Action::Flush,
            Action::Event(events[1]),
            Action::Flush,
            Action::Close(Exit::Requested),
            Action::Event(events[2]),
            Action::Event(events[3]),
            Action::Flush,
        ]
    );
}

#[test]
fn a_suspended_flush_or_close_starts_a_fresh_budget() {
    struct Drain {
        turns: VecDeque<Turn<Exit>>,
        stall_on_close: bool,
        stalled: bool,
    }
    impl Drain {
        async fn stall_once(&mut self, closing: bool) {
            poll_fn(|cx| {
                if !self.stalled && self.stall_on_close == closing {
                    self.stalled = true;
                    cx.waker().wake_by_ref();
                    Poll::Pending
                } else {
                    Poll::Ready(())
                }
            })
            .await;
        }
    }
    impl Driver for Drain {
        type Exit = Exit;

        fn turn(&mut self) -> impl Future<Output = Turn<Exit>> {
            ready(self.turns.pop_front().unwrap())
        }

        fn flush(&mut self) -> impl Future<Output = ()> {
            self.stall_once(false)
        }

        fn close(&mut self, _: &Exit) -> impl Future<Output = ()> {
            self.stall_once(true)
        }
    }

    for stall_on_close in [false, true] {
        let mut script = Drain {
            turns: [
                Turn::Continue,
                Turn::Drain(Exit::Requested),
                Turn::Closed(Exit::Disconnected),
            ]
            .into(),
            stall_on_close,
            stalled: false,
        };
        let mut actor = pin!(run(&mut script, TurnBudget::new(2).unwrap()));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(actor.as_mut().poll(&mut cx).is_pending());
        // Without a reset, completing Drain would exhaust the budget
        // and defer the Closed event to a third poll.
        assert_eq!(actor.as_mut().poll(&mut cx), Poll::Ready(Exit::Requested));
    }
}

#[test]
fn cancellation_overrides_a_drain_and_leaves_the_backlog_alone() {
    let mut script = Script {
        events: [
            Turn::Drain(Exit::Requested),
            Turn::Stop(Exit::Cancelled),
            Turn::Continue,
        ]
        .into(),
        ..Script::default()
    };
    let result =
        pin!(run(&mut script, TurnBudget::default())).poll(&mut Context::from_waker(Waker::noop()));
    assert_eq!(result, Poll::Ready(Exit::Cancelled));
    assert_eq!(script.events, [Turn::Continue]);
    assert_eq!(script.trace.last(), Some(&Action::Flush));
}

struct Messages<T>(VecDeque<T>);

impl<T> Inbox for Messages<T> {
    type Message = T;
    fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Option<T>> {
        Poll::Ready(self.0.pop_front())
    }
}

#[test]
fn a_suspended_handler_resumes_once_with_a_fresh_budget() {
    let messages = Messages([1, 2, 3, 4].into());
    let total = Cell::new(0);
    let mut actor = pin!(run_mailbox(
        messages,
        TurnBudget::new(2).unwrap(),
        async |n| {
            total.set(total.get() + n);
            if n == 2 {
                let mut pending = true;
                poll_fn(|cx| {
                    if std::mem::take(&mut pending) {
                        cx.waker().wake_by_ref();
                        Poll::Pending
                    } else {
                        Poll::Ready(())
                    }
                })
                .await;
            }
            ControlFlow::<()>::Continue(())
        }
    ));
    let mut cx = Context::from_waker(Waker::noop());
    assert!(actor.as_mut().poll(&mut cx).is_pending());
    assert_eq!(total.get(), 3);
    assert!(actor.as_mut().poll(&mut cx).is_pending());
    assert_eq!(total.get(), 6);
    assert_eq!(actor.as_mut().poll(&mut cx), Poll::Ready(None));
    assert_eq!(total.get(), 10);
}

#[test]
fn a_break_returns_the_result_without_dispatching_another_message() {
    let inbox = Messages([1, 2, 0, 4].into());
    let mut count = 0;
    let output = pin!(run_mailbox(inbox, TurnBudget::default(), async |n| {
        if n == 0 {
            return ControlFlow::Break(count);
        }
        count += n;
        ControlFlow::Continue(())
    }))
    .poll(&mut Context::from_waker(Waker::noop()));
    assert_eq!(output, Poll::Ready(Some(3)));
    assert_eq!(count, 3);
}

#[test]
fn a_local_mailbox_can_defer_the_wake_to_its_host() {
    use std::future::pending;
    use std::rc::Rc;

    struct LocalInbox(Rc<Cell<usize>>);

    impl Inbox for LocalInbox {
        type Message = ();

        fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Option<()>> {
            self.0.set(self.0.get() + 1);
            Poll::Ready(Some(()))
        }

        fn yield_now(&mut self) -> impl Future<Output = ()> {
            // Simulate a host that has not yet resumed this task.
            pending()
        }
    }

    let polls = Rc::new(Cell::new(0));
    let counter = Arc::new(WakeCount::default());
    let waker = Waker::from(counter.clone());
    let mut cx = Context::from_waker(&waker);
    let mut actor = pin!(run_mailbox(
        LocalInbox(polls.clone()),
        TurnBudget::new(3).unwrap(),
        async |()| ControlFlow::<()>::Continue(()),
    ));
    assert!(actor.as_mut().poll(&mut cx).is_pending());
    assert!(actor.as_mut().poll(&mut cx).is_pending());
    assert_eq!(polls.get(), 3);
    assert_eq!(counter.0.load(Ordering::Relaxed), 0);
}
