//! The receiver keeps Tokio's backpressure, FIFO order and disconnect behavior.

use std::ops::ControlFlow;

use acton_executor::{run_mailbox, TurnBudget};
use acton_tokio::TokioInbox;
use tokio::sync::mpsc::{channel, error::TrySendError};

async fn record(inbox: TokioInbox<u8>) -> Option<u32> {
    let mut digits = 0;
    run_mailbox(inbox, TurnBudget::new(2).unwrap(), async move |digit| {
        if digit == 0 {
            return ControlFlow::Break(digits);
        }
        digits = digits * 10 + u32::from(digit);
        ControlFlow::Continue(())
    })
    .await
}

#[tokio::test]
async fn preserves_order_across_backpressure_and_stops_explicitly() {
    let (tx, rx) = channel(2);
    tx.try_send(1).unwrap();
    tx.try_send(2).unwrap();
    assert_eq!(tx.try_send(3), Err(TrySendError::Full(3)));

    let actor = tokio::spawn(record(TokioInbox::new(rx)));
    tx.send(3).await.unwrap();
    tx.send(0).await.unwrap();
    assert_eq!(actor.await.unwrap(), Some(123));
    assert!(tx.is_closed());
}

#[tokio::test]
async fn drains_accepted_work_before_reporting_a_disconnect() {
    let (tx, rx) = channel(2);
    tx.try_send(4).unwrap();
    tx.try_send(5).unwrap();
    drop(tx);

    let mut seen = Vec::new();
    let outcome = run_mailbox(TokioInbox::from(rx), TurnBudget::default(), async |value| {
        seen.push(value);
        ControlFlow::<()>::Continue(())
    })
    .await;
    assert_eq!(outcome, None);
    assert_eq!(seen, [4, 5]);
}

#[test]
fn returning_the_receiver_preserves_queued_mail() {
    let (tx, rx) = channel(1);
    tx.try_send(42).unwrap();
    let mut returned = TokioInbox::new(rx).into_inner();
    assert_eq!(returned.try_recv(), Ok(42));
}
