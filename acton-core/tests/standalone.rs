//! Actor contracts exercised from a synchronous entry point, without a host runtime.

use core::{
    cell::Cell,
    future::{pending, ready, Future},
    pin::pin,
};

use acton_core::{
    executor::{Idle, Scheduler, Task},
    prelude::*,
};

#[path = "../examples/temperature/model.rs"]
mod model;
#[path = "../examples/temperature/standalone.rs"]
mod standalone;

#[test]
fn independent_tasks_drain_replies_and_reuse_static_storage() {
    assert_eq!(standalone::exercise_twice(), Some(model::EXPECTED));
}

struct Count<'a>(&'a Cell<u32>);

impl Actor for Count<'_> {
    type Message = ();

    fn handle(&mut self, (): ()) -> impl Future<Output = Control> {
        self.0.set(self.0.get() + 1);
        ready(Control::Continue)
    }
}

#[test]
fn a_busy_actor_gives_the_peer_a_turn_at_its_budget() {
    static SCHEDULER: Scheduler<2> = Scheduler::new();
    let mailbox = Mailbox::<(), 8>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    for _ in 0..8 {
        handle.try_send(()).unwrap();
    }

    let count = Cell::new(0);
    let mut actor = Count(&count);
    let mut worker = pin!(Task::new(
        inbox
            .with_turn_budget(TurnBudget::new(2).unwrap())
            .run(&mut actor)
    ));
    let mut peer = pin!(Task::new(async {
        let observed = count.get();
        handle.stop().await;
        observed
    }));
    {
        let mut runner = SCHEDULER.try_start().unwrap();
        runner.spawn(worker.as_mut()).unwrap();
        runner.spawn(peer.as_mut()).unwrap();
        runner.run().unwrap();
    }
    assert_eq!(peer.as_mut().take_output(), Some(2));
    assert_eq!(worker.as_mut().take_output(), Some(Exit::Drained));
    assert_eq!(count.get(), 8);
}

struct Read;

impl Request for Read {
    type Response = u8;
}

struct Paused;
impl Actor for Paused {
    type Message = Call<'static, Read>;

    async fn handle(&mut self, call: Self::Message) -> Control {
        pending::<()>().await;
        drop(call);
        Control::Continue
    }
}

#[test]
fn cancelling_a_suspended_actor_wakes_an_independently_scheduled_caller() {
    static CALLER: Scheduler<1> = Scheduler::new();
    static WORKER: Scheduler<1> = Scheduler::new();
    static ANSWER: ReplySlot<u8> = ReplySlot::new();
    let mailbox = Mailbox::<_, 1>::new();
    let (handle, inbox) = mailbox.open().unwrap();
    let mut actor = Paused;
    let mut worker = pin!(Task::new(inbox.run(&mut actor)));
    let mut client = pin!(Task::new(handle.ask_in(Read, &ANSWER)));
    {
        let mut caller = CALLER.try_start().unwrap();
        let mut service = WORKER.try_start().unwrap();
        caller.spawn(client.as_mut()).unwrap();
        service.spawn(worker.as_mut()).unwrap();
        assert_eq!(caller.run(), Err(Idle));
        assert_eq!(service.run(), Err(Idle));
        assert!(matches!(mailbox.open(), Err(OpenError::Busy)));
        service.cancel_all();
        assert!(handle.is_closed());
        // The cancelled task's storage is still pinned and the runner is alive.
        // The future itself, including its inbox and responder, must be gone.
        let (fresh, _inbox) = mailbox.open().unwrap();
        assert!(!fresh.is_closed());
        caller.run().unwrap();
    }
    assert_eq!(worker.as_mut().take_output(), None);
    assert_eq!(client.as_mut().take_output(), Some(Err(AskError::NoReply)));
}
