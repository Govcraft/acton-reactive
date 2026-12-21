use core::future::{poll_fn, Future};
use core::ops::{AsyncFnMut, ControlFlow};
use core::task::{Context, Poll};

use crate::{run, Driver, Turn, TurnBudget};

/// A typed source of messages for one actor.
///
/// Enable `tokio` for a bounded Tokio MPSC receiver or `embassy-sync` for an
/// Embassy channel receiver. Other transports can implement this trait directly.
pub trait Inbox {
    /// The message type delivered to the handler.
    type Message;

    /// Poll the next message, registering the current waker when pending.
    /// Return `Poll::Ready(None)` once no more messages can arrive.
    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<Self::Message>>;

    /// Yield after a full turn budget. Override this for runtimes that defer
    /// requeuing the task until other work has had a chance to run.
    fn yield_now(&mut self) -> impl Future<Output = ()> {
        crate::yield_once()
    }
}

#[cfg(feature = "tokio")]
impl<T> Inbox for tokio::sync::mpsc::Receiver<T> {
    type Message = T;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.poll_recv(cx)
    }

    fn yield_now(&mut self) -> impl Future<Output = ()> {
        tokio::task::yield_now()
    }
}

#[cfg(feature = "embassy-sync")]
impl<M, T, const N: usize> Inbox for embassy_sync::channel::Receiver<'_, M, T, N>
where
    M: embassy_sync::blocking_mutex::raw::RawMutex,
{
    type Message = T;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<T>> {
        self.poll_receive(cx).map(Some)
    }
}

struct Mailbox<I, F> {
    inbox: I,
    handle: F,
}

impl<I, F, R> Driver for Mailbox<I, F>
where
    I: Inbox,
    F: AsyncFnMut(I::Message) -> ControlFlow<R>,
{
    type Exit = Option<R>;

    fn yield_now(&mut self) -> impl Future<Output = ()> {
        self.inbox.yield_now()
    }

    async fn turn(&mut self) -> Turn<Self::Exit> {
        let Some(message) = poll_fn(|cx| self.inbox.poll_next(cx)).await else {
            return Turn::Closed(None);
        };
        match (self.handle)(message).await {
            ControlFlow::Continue(()) => Turn::Continue,
            ControlFlow::Break(result) => Turn::Stop(Some(result)),
        }
    }
}

/// Runs a sequential actor with a typed inbox and a borrowing async handler.
///
/// Return [`ControlFlow::Continue`] to process the next message or
/// [`ControlFlow::Break`] to stop immediately with a result. Returns `None` if
/// the inbox closes first. Embassy channels stay open, so use an explicit
/// stop message. The caller owns any messages left in a shared channel.
///
/// ```
/// use acton_executor::{run_mailbox, Inbox, TurnBudget};
/// use core::ops::ControlFlow;
///
/// async fn counter(inbox: impl Inbox<Message = u32>) -> Option<u32> {
///     let mut total = 0_u32;
///     run_mailbox(inbox, TurnBudget::default(), async move |increment| {
///         if increment == 0 {
///             return ControlFlow::Break(total);
///         }
///         total = total.saturating_add(increment);
///         ControlFlow::Continue(())
///     }).await
/// }
/// ```
pub async fn run_mailbox<I, R>(
    inbox: I,
    budget: TurnBudget,
    handle: impl AsyncFnMut(I::Message) -> ControlFlow<R>,
) -> Option<R>
where
    I: Inbox,
{
    run(&mut Mailbox { inbox, handle }, budget).await
}
