use super::{wire, Client, Error, Exchange, Rpc};
use crate::{link::Route, ActorHandle, Call, ReplySlot};

/// A typed actor reference with a replaceable local or remote binding.
///
/// Choose a binding outside the calling actor's business logic. A local
/// operation borrows one [`ReplySlot`] and uses the mailbox directly. A
/// remote operation caches an authorized alias, re-resolving after a
/// reconnect or explicit route withdrawal. Neither binding migrates the
/// actor's state. Change destinations only at a safe application boundary.
pub struct ActorRef<'a, 's, R: Rpc, T, const MAX: usize = 128, const N: usize = 1> {
    target: Target<'a, 's, R, T, MAX, N>,
}

enum Target<'a, 's, R: Rpc, T, const MAX: usize, const N: usize> {
    Local {
        handle: &'a ActorHandle<'a, Call<'s, R>, N>,
        slot: &'s ReplySlot<R::Response>,
    },
    Remote {
        client: &'a Client<T, MAX>,
        uri: &'a str,
        cached: Option<Route>,
    },
}

impl<'a, 's, R: Rpc, T: Exchange, const MAX: usize, const N: usize> ActorRef<'a, 's, R, T, MAX, N> {
    /// Use a local actor accepting a typed call, with caller-owned reply storage.
    pub const fn local(
        handle: &'a ActorHandle<'a, Call<'s, R>, N>,
        slot: &'s ReplySlot<R::Response>,
    ) -> Self {
        Self {
            target: Target::Local { handle, slot },
        }
    }

    /// Resolve the canonical agent URI and operation name on the first call.
    /// An address never grants access by itself.
    pub fn remote(client: &'a Client<T, MAX>, uri: &'a str) -> Result<Self, Error> {
        wire::validate(uri, R::NAME)?;
        Ok(Self {
            target: Target::Remote {
                client,
                uri,
                cached: None,
            },
        })
    }

    /// Direct subsequent requests to the local mailbox.
    pub const fn bind_local(
        &mut self,
        handle: &'a ActorHandle<'a, Call<'s, R>, N>,
        slot: &'s ReplySlot<R::Response>,
    ) {
        *self = Self::local(handle, slot);
    }

    /// Replace the current destination. Invalid input leaves the old binding intact.
    pub fn bind_remote(&mut self, client: &'a Client<T, MAX>, uri: &'a str) -> Result<(), Error> {
        *self = Self::remote(client, uri)?;
        Ok(())
    }

    /// Submit a request and await its typed answer. Dropping the future
    /// stops waiting but cannot undo an operation already admitted.
    pub async fn ask(&mut self, request: R) -> Result<R::Response, Error> {
        match &mut self.target {
            Target::Local { handle, slot } => Ok(handle.ask_in(request, slot).await?),
            Target::Remote {
                client,
                uri,
                cached,
            } => client.call(uri, cached, request).await,
        }
    }
}
