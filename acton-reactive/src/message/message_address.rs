/*
 * Copyright (c) 2024. Govcraft
 *
 * Licensed under either of
 *   * Apache License, Version 2.0 (the "License");
 *     you may not use this file except in compliance with the License.
 *     You may obtain a copy of the License at http://www.apache.org/licenses/LICENSE-2.0
 *   * MIT license: http://opensource.org/licenses/MIT
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the applicable License for the specific language governing permissions and
 * limitations under that License.
 */

use std::fmt;
use std::sync::{Arc, OnceLock};

use acton_ern::Ern;

use crate::common::ActorSender;
use crate::message::{Envelope, Payload};
use crate::runtime::mpsc::error::TrySendError;
use crate::runtime::sync::oneshot;

/// An actor's inbox and identity, shared by all messages on the same route.
///
/// A private reply address holds one answer. Its diagnostic identifier
/// is assigned on first use and shared by every clone.
#[derive(Clone)]
pub struct MessageAddress(Arc<Endpoint>);

struct Endpoint {
    route: Route,
    id: OnceLock<Ern>,
}

#[derive(Debug)]
enum Route {
    Inbox(ActorSender),
    Reply(oneshot::Sender<Payload>),
}

pub(super) enum Delivery<'a> {
    Accepted,
    Closed,
    Full(&'a ActorSender, Envelope),
}

impl MessageAddress {
    /// Pairs an actor's inbox sender with its identifier.
    pub fn new(address: ActorSender, sender: Ern) -> Self {
        Self(Arc::new(Endpoint {
            route: Route::Inbox(address),
            id: OnceLock::from(sender),
        }))
    }

    pub(crate) fn for_reply() -> (Self, oneshot::Receiver<Payload>) {
        let (sender, receiver) = oneshot::channel();
        let address = Self(Arc::new(Endpoint {
            route: Route::Reply(sender),
            id: OnceLock::new(),
        }));
        (address, receiver)
    }

    /// Only an actor handle owns a regular inbox. A caller-supplied
    /// address can also be a private reply and must use `admit`.
    pub(crate) fn channel(&self) -> &ActorSender {
        match &self.0.route {
            Route::Inbox(channel) => channel,
            Route::Reply(_) => unreachable!("an actor handle always owns an inbox"),
        }
    }

    /// Replies end at the caller. Only an actor can use a return route.
    pub(super) fn admit(&self, message: Payload, reply_to: impl FnOnce() -> Self) -> Delivery<'_> {
        match &self.0.route {
            Route::Inbox(channel) => match channel.try_send(Envelope::new(message, reply_to())) {
                Ok(()) => Delivery::Accepted,
                Err(TrySendError::Closed(_)) => Delivery::Closed,
                Err(TrySendError::Full(pending)) => Delivery::Full(channel, pending),
            },
            Route::Reply(slot) => match slot.send(message) {
                Ok(()) => Delivery::Accepted,
                Err(_) => Delivery::Closed,
            },
        }
    }

    pub(crate) fn id(&self) -> &Ern {
        self.0
            .id
            .get_or_init(|| Ern::with_root("ask-reply").unwrap_or_default())
    }

    /// Returns the root name component of the actor's identifier.
    #[must_use]
    pub fn name(&self) -> &str {
        self.id().root().as_str()
    }
}

impl PartialEq for MessageAddress {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.id() == other.id()
    }
}

impl fmt::Debug for MessageAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MessageAddress")
            .field("address", &self.0.route)
            .field("sender", self.id())
            .finish()
    }
}

impl Default for MessageAddress {
    /// Creates a placeholder with a closed inbox.
    fn default() -> Self {
        let (outbox, _) = crate::runtime::mpsc::channel(1);
        Self::new(outbox, Ern::default())
    }
}

#[cfg(test)]
mod tests {
    use super::{Ern, MessageAddress};
    use crate::runtime::mpsc;

    #[test]
    fn reply_addresses_are_unique_and_clones_share_the_first_observation() {
        let (reply, _receiver) = MessageAddress::for_reply();
        let copy = reply.clone();
        assert!(reply.0.id.get().is_none());
        let name = std::thread::scope(|scope| {
            let peer = scope.spawn(|| copy.name());
            let local = reply.name();
            assert_eq!(local, peer.join().unwrap());
            local
        });
        assert_eq!(name, copy.name());
        assert_eq!(reply, copy);

        let (other, _other_receiver) = MessageAddress::for_reply();
        assert_ne!(reply, other);
        assert_ne!(name, other.name());
    }

    #[test]
    fn replacing_a_mailbox_preserves_named_address_equality() {
        let id = Ern::with_root("mailbox").unwrap();
        let original = MessageAddress::new(mpsc::channel(1).0, id.clone());
        let replacement = MessageAddress::new(mpsc::channel(1).0, id.clone());
        assert_eq!(original, replacement);
        assert_eq!(replacement.name(), id.root().as_str());
        assert!(!original.channel().same_channel(replacement.channel()));
    }

    #[test]
    fn default_address_is_closed() {
        assert!(MessageAddress::default().channel().is_closed());
    }
}
