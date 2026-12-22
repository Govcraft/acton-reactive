//! Runtime-independent coordination for hosted Acton tasks.
//!
//! Use [`watch`] for a changing snapshot, [`SetOnce`] for a shared result,
//! [`oneshot`] to transfer a single value, and [`CancellationToken`] to
//! stop a tree of related tasks. Any executor can drive these futures.

mod cancellation;
mod once;
pub mod oneshot;
pub mod watch;

pub use cancellation::{CancellationToken, WaitForCancellationFutureOwned};
pub use once::SetOnce;
