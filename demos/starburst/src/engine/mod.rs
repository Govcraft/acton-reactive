//! The actors and what they say to each other.
//!
//! Every star is an actor that owns its place and its velocity. It feels
//! what is around it, works out which way that takes it, and lays out a
//! feeler: that way, up to where it will look again. The feeler is its mark
//! in its region.
//!
//! A region is the sky or a cluster. It supervises its stars, and now and
//! then adds up their marks to a field, which all of them feel. No star
//! ever asks who is close to it. The region holds the feelers against each
//! other, and where two cross it knows both stars and when they meet, and
//! tells them.
//!
//! Several hosts can share a sky. Then each looks after a patch of it, and
//! has a ferry for every other patch, which stands for the region there.
//!
//! What happens to a star comes as a message: to become part of another, to
//! take one in, to move to another region, or that a supernova hit it. All
//! matter that changes hands travels in a message too, so that none is lost
//! or made. What a star still holds when it is stopped falls back to its
//! region as gas.

mod abroad;
mod agenda;
mod fabric;
mod messages;
mod region;
mod sky;
mod star;
mod watch;

pub use abroad::Letter;
pub use sky::{tend, Post};
pub use watch::{Books, Dawn, Order, Portrait, Punctuality, Report, Sighting, Watch, LATE};

use crate::matter::Matter;
use acton_reactive::prelude::*;
use messages::Fallback;
use std::error::Error;
use std::future::Future;
use std::pin::Pin;

/// Why the sky stopped.
pub type Trouble = Box<dyn Error + Send + Sync>;

/// What a handler still has to send once it has changed its actor.
type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Sends a message without minding whether anyone is there to get it.
async fn tell(to: &ActorHandle, message: impl ActonMessage + 'static) {
    to.create_envelope(None).try_send(message).await.ok();
}

/// Sends a message that carries matter. If nobody is there to get it, the
/// matter is added to `lost`.
async fn carry(
    to: &ActorHandle,
    message: impl ActonMessage + 'static,
    matter: Matter,
    lost: &mut Matter,
) {
    if to.create_envelope(None).try_send(message).await.is_err() {
        *lost += matter;
    }
}

/// Gives matter that reached nobody to whoever keeps what nobody holds:
/// its region, as gas.
async fn recover(keeper: Option<&ActorHandle>, lost: Matter) {
    if let (Some(keeper), true) = (keeper, lost.mass() > 0.0) {
        tell(keeper, Fallback(lost)).await;
    }
}
