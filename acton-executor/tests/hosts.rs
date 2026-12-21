//! Run one stateful handler against both bounded channel implementations.

#![cfg(any(feature = "tokio", feature = "embassy-sync"))]

use core::ops::ControlFlow;

use acton_executor::{run_mailbox, Inbox, TurnBudget};
use acton_macro::{acton_actor, acton_message};

#[acton_actor]
struct Recorder {
    digits: u32,
}

#[acton_message]
enum Command {
    Digit(u8),
    Stop,
}

async fn record(inbox: impl Inbox<Message = Command>) -> Option<u32> {
    let mut state = Recorder::default();
    run_mailbox(
        inbox,
        TurnBudget::new(2).unwrap(),
        async move |message| match message {
            Command::Digit(digit) => {
                state.digits = state.digits * 10 + u32::from(digit);
                ControlFlow::Continue(())
            }
            Command::Stop => ControlFlow::Break(state.digits),
        },
    )
    .await
}

#[cfg(feature = "tokio")]
#[tokio::test]
async fn tokio_preserves_order_across_backpressure_and_distinguishes_a_disconnect() {
    use tokio::sync::mpsc::{channel, error::TrySendError};

    let (tx, rx) = channel(2);
    tx.try_send(Command::Digit(1)).unwrap();
    tx.try_send(Command::Digit(2)).unwrap();
    assert!(matches!(
        tx.try_send(Command::Digit(3)),
        Err(TrySendError::Full(_))
    ));
    let actor = tokio::spawn(record(rx));
    tx.send(Command::Digit(3)).await.unwrap();
    tx.send(Command::Stop).await.unwrap();
    assert_eq!(actor.await.unwrap(), Some(123));

    let (tx, rx) = channel(1);
    let actor = tokio::spawn(record(rx));
    tx.send(Command::Digit(4)).await.unwrap();
    drop(tx);
    assert_eq!(actor.await.unwrap(), None);
}

#[cfg(feature = "embassy-sync")]
mod embassy {
    use embassy_executor::{Executor, SendSpawner, SpawnError};
    use embassy_sync::blocking_mutex::raw::CriticalSectionRawMutex;
    use embassy_sync::channel::{Channel, TrySendError};
    use embassy_sync::signal::Signal;

    use super::{record, Command};

    static INBOX: Channel<CriticalSectionRawMutex, Command, 2> = Channel::new();
    static RESULT: Signal<CriticalSectionRawMutex, Option<u32>> = Signal::new();
    static DONE: Signal<CriticalSectionRawMutex, ()> = Signal::new();

    #[embassy_executor::task]
    async fn actor() {
        RESULT.signal(record(INBOX.receiver()).await);
    }

    #[embassy_executor::task]
    async fn exercise(spawner: SendSpawner) {
        INBOX.try_send(Command::Digit(1)).unwrap();
        INBOX.try_send(Command::Digit(2)).unwrap();
        assert!(matches!(
            INBOX.try_send(Command::Digit(3)),
            Err(TrySendError::Full(_))
        ));
        spawner.spawn(actor().unwrap());
        assert!(matches!(actor(), Err(SpawnError::Busy)));
        INBOX.send(Command::Digit(3)).await;
        INBOX.send(Command::Stop).await;
        assert_eq!(RESULT.wait().await, Some(123));

        // A clean stop releases the single static task slot. Reuse the
        // drained channel, but start with a fresh instance of the model.
        spawner.spawn(actor().unwrap());
        INBOX.send(Command::Digit(4)).await;
        INBOX.send(Command::Stop).await;
        assert_eq!(RESULT.wait().await, Some(4));
        DONE.signal(());
    }

    #[test]
    fn bounded_mailbox_preserves_order_and_the_task_slot_can_be_reused() {
        static EXECUTOR: static_cell::StaticCell<Executor> = static_cell::StaticCell::new();
        let executor = EXECUTOR.init_with(Executor::new);
        executor.run_until(
            |spawner| spawner.spawn(exercise(spawner.make_send()).unwrap()),
            || DONE.signaled(),
        );
    }
}
