//! Acton actors, bounded producers and request/reply across Tokio workers.
use std::future::{ready, Future};

use acton_core::prelude::*;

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
