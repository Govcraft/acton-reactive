#![no_std]
#![forbid(unsafe_code, missing_docs)]

//! Portable actors with typed messages, bounded mailboxes and one-shot replies.
//!
//! Open a [`Mailbox`], give its [`Inbox`] to one actor task, and clone its
//! [`ActorHandle`] for producers. The host polls the task. The same [`Actor`]
//! implementation can run in a local executor or in a multithreaded runtime.
//!
//! By default all storage is supplied by the caller. The `alloc` feature adds
//! owned mailboxes and a fresh reply slot per ask. The optional `tokio` feature
//! uses Tokio's deferred yield. Bare-metal applications supply a critical section.
//!
//! ```
//! use acton_core::prelude::*;
//! use core::future::{ready, Future};
//!
//! #[acton_actor]
//! struct Counter(u32);
//!
//! impl Actor for Counter {
//!     type Message = u32;
//!
//!     fn handle(&mut self, delta: u32) -> impl Future<Output = Control> {
//!         self.0 += delta;
//!         ready(Control::Continue)
//!     }
//! }
//!
//! # embassy_futures::block_on(async {
//! let mailbox = Mailbox::<u32, 2>::new();
//! let (handle, inbox) = mailbox.open().unwrap();
//! handle.try_send(2).unwrap();
//! handle.try_send(3).unwrap();
//! handle.close();
//! let mut counter = Counter::default();
//! assert_eq!(inbox.run(&mut counter).await, Exit::Drained);
//! assert_eq!(counter.0, 5);
//! # });
//! ```

mod actor;
mod error;
mod mailbox;
mod request;
mod shared;

pub use acton_executor::TurnBudget;
pub use acton_macro::{acton_actor, acton_message};
pub use actor::{Actor, Control, Exit};
pub use error::{AskError, OpenError, SendError, TrySendError};
#[cfg(feature = "alloc")]
pub use mailbox::channel;
pub use mailbox::{ActorHandle, Inbox, Mailbox};
pub use request::{Call, ReplySlot, Request, Responder};

/// Common imports for portable actors.
pub mod prelude {
    #[cfg(feature = "alloc")]
    pub use crate::channel;
    pub use crate::{
        acton_actor, acton_message, Actor, ActorHandle, AskError, Call, Control, Exit, Inbox,
        Mailbox, OpenError, ReplySlot, Request, Responder, SendError, TrySendError, TurnBudget,
    };
}
