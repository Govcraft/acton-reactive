//! Runtime-independent coordination for hosted Acton tasks.
//!
//! Use [`watch`] for a changing snapshot, [`SetOnce`] for a single result,
//! and [`CancellationToken`] to stop a tree of related tasks. These futures
//! can be driven by any executor.

mod cancellation;
mod once;
pub mod watch;

pub use cancellation::{CancellationToken, WaitForCancellationFutureOwned};
pub use once::SetOnce;
