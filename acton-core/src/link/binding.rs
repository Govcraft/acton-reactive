use super::{Error, Frame, Kind, Route};
use crate::{ActorHandle, AskError, Call, ReplySlot, Request, TrySendError};

/// One device export, tied to a specific mailbox instance and wire route.
///
/// Keep this binding across registrations and disconnects. Each alias has
/// its own binding. The gateway must never reuse an earlier session after
/// the device loses its in-memory state.
pub struct Binding<'m, M, const N: usize> {
    route: Route,
    target: Option<ActorHandle<'m, M, N>>,
}

impl<'m, M, const N: usize> Binding<'m, M, N> {
    /// Bind a negotiated route to a live actor.
    pub fn new(route: Route, target: ActorHandle<'m, M, N>) -> Result<Self, Error> {
        if target.is_closed() {
            return Err(Error::Closed);
        }
        Ok(Self {
            route,
            target: Some(target),
        })
    }

    /// The most recent registration, preserved across disconnects.
    pub const fn route(&self) -> Route {
        self.route
    }

    /// Invalidate the entire session for this export and drop its handle.
    /// Cancel pending asks before disconnecting.
    pub fn disconnect(&mut self) {
        self.target = None;
    }

    /// Install a later generation of this alias or any alias in a later session.
    /// After disconnect, only a strictly newer session is eligible. A failed
    /// replacement leaves the previous state unchanged.
    pub fn rebind(&mut self, route: Route, target: ActorHandle<'m, M, N>) -> Result<(), Error> {
        let replacement = self.target.is_some()
            && route.session == self.route.session
            && route.alias == self.route.alias
            && route.generation > self.route.generation;
        if !replacement && route.session <= self.route.session {
            return Err(Error::Stale);
        }
        *self = Self::new(route, target)?;
        Ok(())
    }

    fn resolve(&self, frame: Frame<'_>, kind: Kind) -> Result<&ActorHandle<'m, M, N>, Error> {
        if frame.kind() != kind {
            return Err(Error::Kind);
        }
        if frame.route() != self.route {
            return Err(Error::Stale);
        }
        let target = self.target.as_ref().ok_or(Error::Stale)?;
        if target.is_closed() {
            return Err(Error::Closed);
        }
        Ok(target)
    }

    /// Validate the route before decoding a tell. A successful return is a
    /// correlated admission receipt, independent of subsequent processing.
    pub fn try_send<'p>(
        &self,
        frame: Frame<'p>,
        decode: impl FnOnce(&'p [u8]) -> Option<M>,
    ) -> Result<Frame<'static>, Error> {
        let target = self.resolve(frame, Kind::Tell)?;
        let message = decode(frame.payload()).ok_or(Error::Payload)?;
        target.try_send(message).map_err(|err| match err {
            TrySendError::Closed(_) => Error::Closed,
            TrySendError::Full(_) => Error::Full,
        })?;
        Frame::new(Kind::Accepted, frame.route(), frame.correlation(), &[])
    }

    /// Decode a request, wait for mailbox space, then await its typed answer.
    /// Encode that answer with [`Frame::reply`] on the original frame.
    /// Dropping the future releases the reply slot and cannot revoke work
    /// already admitted to the mailbox.
    pub async fn ask_in<'p, 's, R: Request>(
        &self,
        frame: Frame<'p>,
        slot: &'s ReplySlot<R::Response>,
        decode: impl FnOnce(&'p [u8]) -> Option<R>,
    ) -> Result<R::Response, Error>
    where
        M: From<Call<'s, R>>,
    {
        let target = self.resolve(frame, Kind::Request)?;
        let request = decode(frame.payload()).ok_or(Error::Payload)?;
        target.ask_in(request, slot).await.map_err(|err| match err {
            AskError::Closed => Error::Closed,
            AskError::Busy => Error::Busy,
            AskError::NoReply => Error::NoReply,
            AskError::Exhausted => Error::Exhausted,
        })
    }
}
