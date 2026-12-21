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

use crate::common::ActorSender;
use acton_ern::prelude::*;

/// Represents the addressable endpoint of an actor, combining its identity and inbox channel.
///
/// A `MessageAddress` contains the necessary information to send a message to a specific
/// actor: its unique identifier (`sender`, an [`Ern`]) and the sender half (`address`)
/// of the MPSC channel connected to its inbox.
///
/// This struct is typically used within message envelopes
/// ([`OutboundEnvelope`](crate::message::OutboundEnvelope)) to specify
/// the sender and recipient of a message.
#[derive(Clone, Debug)]
pub struct MessageAddress {
    /// The sender part of the MPSC channel for the actor's inbox.
    pub(crate) address: ActorSender,
    /// The unique identifier (`Ern`) of the actor associated with this address.
    pub(crate) sender: Ern,
}

impl MessageAddress {
    /// Pairs an actor's inbox sender with its identifier.
    pub const fn new(address: ActorSender, sender: Ern) -> Self {
        Self { address, sender }
    }

    /// Returns the root name component of the actor's identifier (`Ern`).
    ///
    /// This provides a simple string representation of the actor's base name.
    #[inline]
    #[must_use]
    pub fn name(&self) -> &str {
        self.sender.root().as_str()
    }
}

impl Default for MessageAddress {
    /// Creates a default `MessageAddress` with a default `Ern` and a closed channel sender.
    ///
    /// This is primarily useful for placeholder initialization before a real address is known.
    /// Messages cannot be successfully sent using the default address's channel sender.
    fn default() -> Self {
        let (outbox, _) = crate::runtime::mpsc::channel(1); // Create a dummy, likely closed sender
        Self::new(outbox, Ern::default())
    }
}

// Unit tests remain unchanged and undocumented
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_return_address() {
        let return_address = MessageAddress::default();
        // The default sender might not *always* be closed immediately,
        // depending on MPSC channel implementation details, but it's not usable.
        // A better test might involve trying to send and expecting an error,
        // but that requires more setup. This assertion is okay for basic check.
        assert!(return_address.address.is_closed());
    }
}
