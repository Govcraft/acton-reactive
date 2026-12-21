use core::future::{ready, Future};

use acton_executor::{Driver, Turn};

use crate::mailbox::Event;
use crate::Inbox;

/// The action to take after a message completes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    /// Receive another message.
    Continue,
    /// Close admission, then handle all messages already accepted.
    Drain,
    /// Close admission and discard the remaining messages.
    Stop,
}

/// How an actor completed. Dropping its task cancels it without an exit value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// All accepted messages were processed.
    Drained,
    /// The actor chose to stop immediately.
    Stopped,
}

/// A sequential actor. Each call can borrow its state across awaits.
///
/// The host decides whether the resulting task needs to be `Send`. Messages
/// can be move-only and may include a one-shot [`crate::Responder`].
pub trait Actor {
    /// The type accepted by the actor's mailbox.
    type Message;

    /// Runs once before the first receive.
    fn on_start(&mut self) -> impl Future<Output = ()> {
        ready(())
    }

    /// Handles one message and chooses whether to keep running.
    fn handle(&mut self, message: Self::Message) -> impl Future<Output = Control>;

    /// Runs once after admission closes and before draining or discarding mail.
    fn before_stop(&mut self) -> impl Future<Output = ()> {
        ready(())
    }

    /// Runs once after the last message and before releasing the mailbox.
    fn after_stop(&mut self, _exit: Exit) -> impl Future<Output = ()> {
        ready(())
    }
}

struct Task<'a, 'mail, A: Actor, const N: usize> {
    actor: &'a mut A,
    inbox: Inbox<'mail, A::Message, N>,
    closing: bool,
}

impl<A: Actor, const N: usize> Task<'_, '_, A, N> {
    async fn begin_stop(&mut self) {
        if !self.closing {
            self.inbox.close();
            self.closing = true;
            self.actor.before_stop().await;
        }
    }
}

impl<A: Actor, const N: usize> Driver for Task<'_, '_, A, N> {
    type Exit = Exit;

    async fn turn(&mut self) -> Turn<Exit> {
        let message = match self.inbox.next(self.closing).await {
            Event::Drain => return Turn::Drain(Exit::Drained),
            Event::Closed => return Turn::Closed(Exit::Drained),
            Event::Message(message, _) => message,
        };
        match self.actor.handle(message).await {
            Control::Continue => Turn::Continue,
            Control::Drain if self.closing => Turn::Continue,
            Control::Drain => Turn::Drain(Exit::Drained),
            Control::Stop => {
                self.begin_stop().await;
                self.inbox.discard();
                Turn::Stop(Exit::Stopped)
            }
        }
    }

    async fn close(&mut self, _reason: &Exit) {
        self.begin_stop().await;
    }

    #[cfg(feature = "tokio")]
    fn yield_now(&mut self) -> impl Future<Output = ()> {
        tokio::task::yield_now()
    }
}

impl<M, const N: usize> Inbox<'_, M, N> {
    /// Runs one actor to completion on the calling task.
    ///
    /// The caller retains the final model. Dropping this future releases the
    /// mailbox and queued responders but cannot run asynchronous cleanup hooks.
    pub async fn run(self, actor: &mut impl Actor<Message = M>) -> Exit {
        let budget = self.budget;
        let mut task = Task {
            actor,
            inbox: self,
            closing: false,
        };
        task.actor.on_start().await;
        let exit = acton_executor::run(&mut task, budget).await;
        task.actor.after_stop(exit).await;
        exit
    }
}
