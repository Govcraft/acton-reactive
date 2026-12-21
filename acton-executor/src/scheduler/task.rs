use core::{
    future::Future,
    pin::Pin,
    task::{Context, Poll},
};

use pin_project_lite::pin_project;

pin_project! {
    /// Caller-owned storage for a future and its eventual output.
    ///
    /// Pin the task before starting a [`super::Runner`]. A runner can hold
    /// tasks of different types, including futures that borrow local state.
    /// Dropping the runner drops unfinished futures in place. Completed
    /// outputs remain here until taken or until the task itself is dropped.
    pub struct Task<F: Future> {
        #[pin]
        future: Option<F>,
        output: Option<F::Output>,
    }
}

impl<F: Future> Task<F> {
    /// Reserves storage without polling the future.
    pub const fn new(future: F) -> Self {
        Self {
            future: Some(future),
            output: None,
        }
    }

    /// Takes the completed result once. A cancelled task has no output.
    pub fn take_output(self: Pin<&mut Self>) -> Option<F::Output> {
        self.project().output.take()
    }

    pub(super) const fn is_live(&self) -> bool {
        self.future.is_some()
    }
}

/// Erase the future and output types only while the runner has exclusive access.
pub(super) trait Runnable {
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()>;
    fn cancel(self: Pin<&mut Self>);
}

impl<F: Future> Runnable for Task<F> {
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        let this = self.project();
        let Some(future) = this.future.as_pin_mut() else {
            return Poll::Ready(());
        };
        *this.output = Some(core::task::ready!(future.poll(cx)));
        Poll::Ready(())
    }

    fn cancel(self: Pin<&mut Self>) {
        self.project().future.set(None);
    }
}
