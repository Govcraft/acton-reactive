//! The actor and its API are identical on two real task hosts.

use std::future::{ready, Future};
use std::sync::atomic::{AtomicBool, Ordering};

use acton_core::prelude::*;
use embassy_executor::{Executor, SendSpawner};

#[acton_message]
struct Snapshot;

impl Request for Snapshot {
    type Response = usize;
}

#[derive(Debug)]
enum Command {
    Increment,
    Snapshot(Call<'static, Snapshot>),
}

impl From<Call<'static, Snapshot>> for Command {
    fn from(value: Call<'static, Snapshot>) -> Self {
        Self::Snapshot(value)
    }
}

#[acton_actor]
struct Counter(usize);

impl Actor for Counter {
    type Message = Command;

    fn handle(&mut self, message: Command) -> impl Future<Output = Control> {
        match message {
            Command::Increment => self.0 += 1,
            Command::Snapshot(call) => call.responder.reply(self.0).unwrap(),
        }
        ready(Control::Continue)
    }
}

async fn drive(inbox: Inbox<'static, Command, 2>) -> usize {
    let mut model = Counter::default();
    let actor = inbox.with_turn_budget(TurnBudget::new(2).unwrap());
    assert_eq!(actor.run(&mut model).await, Exit::Drained);
    model.0
}

static DONE: AtomicBool = AtomicBool::new(false);

#[embassy_executor::task]
async fn counter(inbox: Inbox<'static, Command, 2>, expected: usize) {
    assert_eq!(drive(inbox).await, expected);
}

#[embassy_executor::task]
async fn client(spawner: SendSpawner) {
    static MAIL: Mailbox<Command, 2> = Mailbox::new();
    static REPLY: ReplySlot<usize> = ReplySlot::new();

    // Reuse both the static storage and the single Embassy task slot.
    for expected in [23, 7] {
        let (handle, inbox) = MAIL.open().unwrap();
        spawner.spawn(counter(inbox, expected).unwrap());
        for _ in 0..expected {
            handle.send(Command::Increment).await.unwrap();
        }
        assert_eq!(handle.ask_in(Snapshot, &REPLY).await, Ok(expected));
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

#[cfg(feature = "tokio")]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_producers_deliver_every_accepted_message_once() {
    use std::time::Duration;

    static MAIL: Mailbox<Command, 2> = Mailbox::new();
    static REPLY: ReplySlot<usize> = ReplySlot::new();
    tokio::time::timeout(Duration::from_secs(10), async {
        let (handle, inbox) = MAIL.open().unwrap();
        let actor = tokio::spawn(drive(inbox));
        let mut producers = tokio::task::JoinSet::new();
        for _ in 0..8 {
            let sender = handle.clone();
            producers.spawn(async move {
                for _ in 0..128 {
                    sender.send(Command::Increment).await.unwrap();
                }
            });
        }
        while let Some(done) = producers.join_next().await {
            done.unwrap();
        }
        assert_eq!(handle.ask_in(Snapshot, &REPLY).await, Ok(1024));
        handle.stop().await;
        assert_eq!(actor.await.unwrap(), 1024);
    })
    .await
    .expect("producers must make progress");
}
