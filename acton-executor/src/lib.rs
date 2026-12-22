#![cfg_attr(not(feature = "std"), no_std)]
#![forbid(unsafe_code, missing_docs)]

//! A standalone future scheduler and cooperative actor loop for embedded and hosted Rust.
//!
//! Use [`Scheduler`] to poll independent futures directly, or run each actor
//! on an existing async runtime. Acton bounds consecutive ready turns and
//! preserves the reason for a graceful stop while the inbox drains.
//!
//! Use [`run_mailbox`] for a typed inbox and an async message handler. Implement
//! [`Driver`] for actors that also handle timers, cancellation or batched reads.
//! Neither the fixed-capacity scheduler nor the driver requires a heap or a clock.
//!
//! Enable the `std` feature to schedule owned tasks with `runtime::Builder`.
//! A hosted runtime drives deadlines, channels and cancellation with either
//! one calling thread or a pool of workers.

use core::future::{poll_fn, ready, Future};
use core::num::NonZeroUsize;
use core::pin::Pin;
use core::task::{Context, Poll};
use pin_project_lite::pin_project;

mod mailbox;
#[cfg(feature = "std")]
pub mod runtime;
mod scheduler;

pub use mailbox::{run_mailbox, Inbox};
pub use scheduler::{Busy, Idle, Parker, Runner, Scheduler, SpawnError, Task};

/// Maximum number of consecutive ready turns before returning control to the host.
///
/// A turn may contain an asynchronous handler. The budget cannot interrupt a
/// handler or guarantee a wall-clock deadline. A natural suspension restores
/// the full budget when the host polls the actor again.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TurnBudget(NonZeroUsize);

impl TurnBudget {
    /// Default limit for actors that have no explicit budget.
    pub const DEFAULT: Self = match Self::new(64) {
        Some(budget) => budget,
        None => unreachable!(),
    };

    /// Creates a limit, returning `None` for zero because an actor must make progress.
    pub const fn new(turns: usize) -> Option<Self> {
        match NonZeroUsize::new(turns) {
            Some(limit) => Some(Self(limit)),
            None => None,
        }
    }

    /// Returns the maximum number of ready turns.
    pub const fn get(self) -> usize {
        self.0.get()
    }
}

impl Default for TurnBudget {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The outcome of one [`Driver::turn`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Turn<Exit> {
    /// Finished a message, including an ignored or internal message.
    Continue,
    /// Finish deferred work before taking another message.
    Flush,
    /// Flush, close admission, then process accepted messages until [`Self::Closed`].
    Drain(Exit),
    /// Flush and exit without consuming the rest of the inbox.
    /// This overrides a previously requested drain.
    Stop(Exit),
    /// The inbox is exhausted. The supplied reason applies only if no drain was requested.
    Closed(Exit),
}

/// Supplies one actor's mailbox, handlers and lifecycle operations.
///
/// Keep each turn to one event so the scheduler can account for every message.
/// Implementations can borrow the actor across awaits. A single-threaded host
/// can use thread-local state, while a multithreaded host can require a `Send`
/// future at its spawn boundary.
pub trait Driver {
    /// The value returned to the host when this actor stops.
    type Exit;

    /// Wait for and handle one message, deadline or cancellation.
    fn turn(&mut self) -> impl Future<Output = Turn<Self::Exit>>;

    /// Give the host a scheduling opportunity after a full budget.
    ///
    /// The default requests a wake and returns `Pending` once. Runtimes with
    /// a native deferred wake facility should use it here, so a busy actor
    /// cannot repeatedly put itself ahead of timers and I/O.
    fn yield_now(&mut self) -> impl Future<Output = ()> {
        yield_once()
    }

    /// Finish deferred work before closing admission, on a flush, and at exit.
    /// The default is suitable for actors that complete each handler inline.
    fn flush(&mut self) -> impl Future<Output = ()> {
        ready(())
    }

    /// Stop admitting messages while preserving the accepted backlog.
    /// Drivers returning [`Turn::Drain`] must arrange for [`Turn::Closed`] once
    /// the backlog is exhausted. Other drivers can use the default.
    fn close(&mut self, _reason: &Self::Exit) -> impl Future<Output = ()> {
        ready(())
    }
}

/// Drives an actor until it stops or its mailbox closes.
///
/// A ready actor calls [`Driver::yield_now`] when it exhausts its budget.
/// The host decides which task to run next. A turn that suspends is resumed
/// in place, including when a handler is waiting for I/O. Dropping the returned
/// future cancels execution immediately without running asynchronous cleanup.
pub async fn run<D: Driver>(driver: &mut D, budget: TurnBudget) -> D::Exit {
    let mut draining = None;
    let mut turns = Turns {
        budget,
        remaining: budget.get(),
    };
    loop {
        let outcome = turns.observe(driver.turn()).await;
        match outcome {
            Turn::Continue => {}
            Turn::Flush => turns.observe(driver.flush()).await,
            Turn::Drain(reason) => {
                turns.observe(driver.flush()).await;
                turns.observe(driver.close(&reason)).await;
                draining = Some(reason);
            }
            Turn::Stop(reason) => {
                driver.flush().await;
                return reason;
            }
            Turn::Closed(reason) => {
                driver.flush().await;
                return draining.unwrap_or(reason);
            }
        }
        turns.remaining -= 1;
        if turns.remaining == 0 {
            driver.yield_now().await;
            turns.remaining = budget.get();
        }
    }
}

struct Turns {
    budget: TurnBudget,
    remaining: usize,
}

impl Turns {
    const fn observe<F: Future>(&mut self, future: F) -> Observed<'_, F> {
        Observed {
            future,
            turns: self,
        }
    }
}

pin_project! {
    // Observe each operation in place so the actor only stores the future
    // it is waiting for. A pending flush or close also resets the budget.
    struct Observed<'a, F> {
        #[pin]
        future: F,
        turns: &'a mut Turns,
    }
}

impl<F: Future> Future for Observed<'_, F> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        let result = this.future.poll(cx);
        if result.is_pending() {
            this.turns.remaining = this.turns.budget.get();
        }
        result
    }
}

async fn yield_once() {
    let mut yielded = false;
    poll_fn(move |cx| {
        if yielded {
            Poll::Ready(())
        } else {
            yielded = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    })
    .await;
}
