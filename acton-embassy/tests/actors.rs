//! Exercise Acton's own mailbox on a real Embassy thread executor.

use std::future::{ready, Future};
use std::sync::atomic::{AtomicBool, Ordering};

use acton_core::prelude::*;
use embassy_executor::{Executor, SendSpawner};

#[acton_message]
struct Increment;

impl Request for Increment {
    type Response = usize;
}

#[acton_actor]
struct Counter(usize);

impl Actor for Counter {
    type Message = Call<'static, Increment>;

    fn handle(&mut self, call: Self::Message) -> impl Future<Output = Control> {
        self.0 += 1;
        call.responder.reply(self.0).unwrap();
        ready(Control::Continue)
    }
}

static DONE: AtomicBool = AtomicBool::new(false);

#[embassy_executor::task]
async fn counter(inbox: Inbox<'static, Call<'static, Increment>, 2>, expected: usize) {
    let mut model = Counter::default();
    let actor = inbox.with_turn_budget(TurnBudget::new(2).unwrap());
    assert_eq!(actor.run(&mut model).await, Exit::Drained);
    assert_eq!(model.0, expected);
}

#[embassy_executor::task]
async fn client(spawner: SendSpawner) {
    static MAIL: Mailbox<Call<'static, Increment>, 2> = Mailbox::new();
    static REPLY: ReplySlot<usize> = ReplySlot::new();

    // Reuse the mailbox, reply storage and the single Embassy task slot.
    for expected in [23, 7] {
        let (handle, inbox) = MAIL.open().unwrap();
        spawner.spawn(counter(inbox, expected).unwrap());
        for value in 1..=expected {
            assert_eq!(handle.ask_in(Increment, &REPLY).await, Ok(value));
        }
        handle.stop().await;
    }
    DONE.store(true, Ordering::Release);
}

#[test]
fn embassy_reuses_a_task_and_static_storage_with_a_fresh_model() {
    static EXECUTOR: static_cell::StaticCell<Executor> = static_cell::StaticCell::new();
    let executor = EXECUTOR.init_with(Executor::new);
    executor.run_until(
        |spawner| spawner.spawn(client(spawner.make_send()).unwrap()),
        || DONE.load(Ordering::Acquire),
    );
}
