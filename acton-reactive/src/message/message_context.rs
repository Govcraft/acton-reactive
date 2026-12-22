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

use std::any::Any;
use std::sync::Arc;

use static_assertions::assert_impl_all;

use crate::common::Envelope;
use crate::message::{MessageAddress, OutboundEnvelope};
use crate::runtime::sync::CancellationToken;
use crate::traits::ActonMessage;

/// Represents a record of an event within the actor system.
/// This structure maintains the context of a message, including its content,
/// timing information, and routing details for the actor system.
///
/// # Type Parameters
/// - `S`: The type of the message contained in the event.
#[derive(Clone, Debug)]
pub struct MessageContext<S> {
    /// Trusted identity for incoming IPC only, never ambient actor state.
    #[cfg(feature = "ipc")]
    pub(crate) ipc_context: Option<crate::common::ipc::IpcConnectionContext>,
    /// The actual message payload being transmitted
    pub(crate) message: S,
    // A reply reverses the same two addresses. Build an outbound
    // envelope only if the handler actually asks for one.
    sender: Option<MessageAddress>,
    recipient: MessageAddress,
    cancellation: CancellationToken,
}

impl<S> MessageContext<S> {
    /// An infallible handler owns its delivery. Move a unique payload into
    /// the context, or clone just the value for a shared broadcast. Fallible
    /// handlers keep the original envelope for error recovery.
    pub(crate) fn from_owned(envelope: Envelope, token: &CancellationToken) -> Option<Self>
    where
        S: ActonMessage + Clone,
    {
        #[cfg(feature = "ipc")]
        if crate::common::ipc::security::message_context(envelope.message.as_ref()).is_some() {
            let payload = crate::common::ipc::security::message_payload(envelope.message.as_ref());
            let value = payload.as_any().downcast_ref::<S>()?.clone();
            return Some(Self::from_delivery(value, &envelope, token));
        }

        let payload: Arc<dyn Any + Send + Sync> = envelope.message;
        Some(Self {
            #[cfg(feature = "ipc")]
            ipc_context: None,
            message: Arc::unwrap_or_clone(payload.downcast::<S>().ok()?),
            sender: envelope.reply_to,
            recipient: envelope.recipient,
            cancellation: token.clone(),
        })
    }

    pub(crate) fn from_delivery(
        message: S,
        envelope: &Envelope,
        token: &CancellationToken,
    ) -> Self {
        Self {
            #[cfg(feature = "ipc")]
            ipc_context: crate::common::ipc::security::message_context(envelope.message.as_ref())
                .cloned(),
            message,
            sender: envelope.reply_to.clone(),
            recipient: envelope.recipient.clone(),
            cancellation: token.clone(),
        }
    }

    /// Trusted connection context for a message admitted over IPC.
    ///
    /// Returns `None` for ordinary actor messages. Outbound sends, replies, and
    /// broadcasts do not automatically inherit this context.
    #[cfg(feature = "ipc")]
    #[must_use]
    pub const fn ipc_context(&self) -> Option<&crate::common::ipc::IpcConnectionContext> {
        self.ipc_context.as_ref()
    }

    fn sender(&self) -> &MessageAddress {
        self.sender.as_ref().unwrap_or(&self.recipient)
    }

    /// Recreates the original route from the sender to this actor.
    pub fn origin_envelope(&self) -> OutboundEnvelope {
        OutboundEnvelope::new_with_recipient(
            self.sender().clone(),
            self.recipient.clone(),
            self.cancellation.clone(),
        )
    }

    /// Addresses a reply from this actor to the sender.
    pub fn reply_envelope(&self) -> OutboundEnvelope {
        self.new_envelope(self.sender())
    }

    /// Addresses a message to another actor with this actor as the return address.
    pub fn new_envelope(&self, recipient: &MessageAddress) -> OutboundEnvelope {
        OutboundEnvelope::new_with_recipient(
            self.recipient.clone(),
            recipient.clone(),
            self.cancellation.clone(),
        )
    }

    /// Returns a reference to the message payload
    pub const fn message(&self) -> &S {
        &self.message
    }
}

// This static assertion ensures that MessageContext can be safely sent between threads
// when the generic type parameter is u32. This is important for concurrent processing.
assert_impl_all!(MessageContext<u32>: Send);

// IPC identity must not remove the unwind-safety guarantees of existing contexts.
assert_impl_all!(MessageContext<u32>: std::panic::UnwindSafe, std::panic::RefUnwindSafe);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::mpsc;
    use acton_ern::Ern;

    #[test]
    fn a_direct_delivery_reuses_the_recipient_for_both_directions() {
        let address = MessageAddress::new(mpsc::channel(1).0, Ern::default());
        let mail = Envelope::direct(Arc::new(7_u32), address.clone());
        let ctx = MessageContext::<u32>::from_owned(mail, &CancellationToken::new()).unwrap();
        for route in [ctx.origin_envelope(), ctx.reply_envelope()] {
            assert!(route.reply_to().channel().same_channel(address.channel()));
            assert!(route
                .recipient()
                .as_ref()
                .unwrap()
                .channel()
                .same_channel(address.channel()));
        }
    }

    #[test]
    fn matching_names_do_not_merge_distinct_mailboxes() {
        let id = Ern::default();
        let first = MessageAddress::new(mpsc::channel(1).0, id.clone());
        let next = MessageAddress::new(mpsc::channel(1).0, id);
        let mail = Envelope::new(Arc::new(17_u32), first.clone(), next.clone());
        let token = CancellationToken::new();
        let borrowed = MessageContext::from_delivery(17_u32, &mail, &token);
        let owned = MessageContext::<u32>::from_owned(mail, &token).unwrap();
        for ctx in [owned, borrowed] {
            let reply = ctx.reply_envelope();
            assert!(reply.reply_to().channel().same_channel(next.channel()));
            assert!(reply
                .recipient()
                .as_ref()
                .unwrap()
                .channel()
                .same_channel(first.channel()));
        }
    }
}
