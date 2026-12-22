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

use std::cmp::PartialEq;
use std::fmt::Debug; // Import Debug
use std::future::{ready, Future};
use std::hash::{Hash, Hasher}; // Import Hash and Hasher
use std::sync::Arc;

use futures_util::{future::Either, FutureExt};
use tracing::{error, instrument, trace, trace_span, Instrument, Span};

use crate::common::MessageError;
use crate::message::message_address::{Delivery, MessageAddress};
use crate::message::Payload;
use crate::runtime::sync::CancellationToken;
use crate::traits::ActonMessage;

type DeliveryResult = Result<(), MessageError>;

/// Represents a message prepared for sending, including sender and optional recipient addresses.
///
/// An `OutboundEnvelope` is typically created by an actor (using methods like
/// [`ActorHandleInterface::create_envelope`](crate::traits::ActorHandleInterface::create_envelope))
/// before sending a message. It holds the [`MessageAddress`] of the sender (`return_address`)
/// and optionally the [`MessageAddress`] of the recipient (`recipient_address`).
///
/// The primary methods for dispatching the message are [`OutboundEnvelope::send`] (asynchronous)
/// and [`OutboundEnvelope::reply`] (synchronous wrapper).
///
/// Equality and hashing are based solely on the `return_address`.
#[derive(Clone, Debug)]
pub struct OutboundEnvelope {
    /// The address of the actor sending the message.
    pub(crate) return_address: MessageAddress,
    /// The address of the intended recipient actor, if specified directly.
    /// If `None`, the recipient might be implied (e.g., sending back to `return_address`).
    pub(crate) recipient_address: Option<MessageAddress>,
    /// The cancellation token for the sending actor.
    pub(crate) cancellation_token: CancellationToken,
}

/// Implements equality comparison for `OutboundEnvelope` based on the `return_address`.
impl PartialEq for OutboundEnvelope {
    fn eq(&self, other: &Self) -> bool {
        self.return_address == other.return_address
    }
}

/// Derives `Eq` based on the `PartialEq` implementation.
impl Eq for OutboundEnvelope {}

/// Implements hashing for `OutboundEnvelope` based on the `return_address`.
impl Hash for OutboundEnvelope {
    fn hash<H: Hasher>(&self, state: &mut H) {
        // Hash only based on the return address's sender Ern, consistent with PartialEq.
        self.return_address.id().hash(state);
    }
}

impl OutboundEnvelope {
    /// Creates a new `OutboundEnvelope` with only a return address specified.
    ///
    /// The recipient address is initially set to `None`. Use [`OutboundEnvelope::send`]
    /// or [`OutboundEnvelope::reply`] to send the message, typically back to the
    /// `return_address` if no recipient is set later (though `send_message_inner` logic defaults to `return_address` if `recipient_address` is `None`).
    ///
    /// # Arguments
    ///
    /// * `return_address`: The [`MessageAddress`] of the actor creating this envelope (the sender).
    ///
    /// # Returns
    ///
    /// A new `OutboundEnvelope` instance.
    #[instrument(skip(return_address))]
    pub fn new(return_address: MessageAddress, cancellation_token: CancellationToken) -> Self {
        trace!(sender = %return_address.id(), "Creating new OutboundEnvelope");
        Self {
            return_address,
            recipient_address: None,
            cancellation_token,
        }
    }

    /// Returns a clone of the sender's [`MessageAddress`].
    #[inline]
    #[must_use]
    pub fn reply_to(&self) -> MessageAddress {
        self.return_address.clone()
    }

    /// Returns a reference to the optional recipient's [`MessageAddress`].
    #[inline]
    #[must_use]
    pub const fn recipient(&self) -> &Option<MessageAddress> {
        &self.recipient_address
    }

    /// Crate-internal constructor: Creates a new `OutboundEnvelope` with specified sender and recipient.
    #[instrument(skip(return_address, recipient_address))]
    pub(crate) fn new_with_recipient(
        return_address: MessageAddress,
        recipient_address: MessageAddress,
        cancellation_token: CancellationToken,
    ) -> Self {
        trace!(sender = %return_address.id(), recipient = %recipient_address.id(), "Creating new OutboundEnvelope with recipient");
        Self {
            return_address,
            recipient_address: Some(recipient_address),
            cancellation_token,
        }
    }

    /// Sends a message using this envelope synchronously.
    ///
    /// Schedules delivery on the active Acton runtime. Synchronous callers
    /// share the process-wide runtime and never need to create a worker pool.
    ///
    /// **Recommendation:** Prefer using the asynchronous [`OutboundEnvelope::send`] method
    /// whenever possible, as it integrates better with async workflows.
    ///
    /// # Arguments
    ///
    /// * `message`: The message payload to send. Must implement [`ActonMessage`] and be `'static`.
    ///
    /// # Returns
    ///
    /// * `Ok(())`: If the message was successfully scheduled to be sent (actual delivery depends on the recipient).
    /// * `Err(MessageError)`: Currently, this implementation always returns `Ok(())`, but the signature
    ///   allows for future error handling. Potential errors (like closed channels) are logged internally.
    #[instrument(skip(self, message), fields(message_type = std::any::type_name_of_val(&message)))]
    pub fn reply(&self, message: impl ActonMessage + 'static) -> Result<(), MessageError> {
        let envelope = self.clone();
        crate::runtime::spawn(async move {
            envelope
                .send_message_inner(Span::none(), Payload::local(message))
                .await;
        });
        Ok(())
    }

    fn send_message_inner(&self, span: Span, message: Payload) -> impl Future<Output = ()> + '_ {
        self.send_payload(span, message, |result| {
            if let Err(error) = result {
                error!(sender = %self.return_address.id(), %error, "Message delivery failed");
            }
        })
    }

    /// Sends a message asynchronously using this envelope.
    ///
    /// The recipient is determined by `recipient_address` if `Some`, otherwise it
    /// defaults to `return_address`.
    ///
    /// This is the preferred method for sending messages from within an asynchronous context.
    /// For fire-and-forget scenarios where errors can be ignored, this method logs errors
    /// internally. For explicit error handling, use [`try_send`](OutboundEnvelope::try_send).
    ///
    /// # Arguments
    ///
    /// * `message`: The message payload to send. Must implement [`ActonMessage`] and be `'static`.
    pub async fn send(&self, message: impl ActonMessage + 'static) {
        self.send_message_inner(
            trace_span!("send", message_type = std::any::type_name_of_val(&message)),
            Payload::local(message),
        )
        .await;
    }

    /// Sends a message asynchronously with explicit error handling.
    ///
    /// This method is similar to [`send`](OutboundEnvelope::send), but returns a `Result`
    /// indicating whether the message was successfully delivered to the recipient's channel.
    /// Use this when you need to handle delivery failures explicitly rather than relying
    /// on internal logging.
    ///
    /// # Arguments
    ///
    /// * `message`: The message payload to send. Must implement [`ActonMessage`] and be `'static`.
    ///
    /// # Returns
    ///
    /// * `Ok(())` - The message was successfully queued in the recipient's channel
    /// * `Err(MessageError)` - The message could not be delivered
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The recipient's channel is closed (`MessageError::ChannelClosed`)
    /// - The operation was cancelled (`MessageError::Cancelled`)
    /// - The channel capacity could not be reserved (`MessageError::SendFailed`)
    ///
    /// # Performance
    ///
    /// Uses a fast-path with `try_send()` for the common case when the channel has capacity.
    pub async fn try_send(&self, message: impl ActonMessage + 'static) -> Result<(), MessageError> {
        self.send_payload(
            trace_span!(
                "try_send",
                message_type = std::any::type_name_of_val(&message)
            ),
            Payload::local(message),
            std::convert::identity,
        )
        .await
    }

    /// Sends an already-erased message with explicit error handling.
    ///
    /// The body of [`try_send`](Self::try_send), reachable for callers that
    /// hold `Arc<dyn ActonMessage>` rather than a concrete type — a scheduled
    /// send, which clones one copy of its payload per tick, is the reason this
    /// exists. The public [`send_arc`](Self::send_arc) and
    /// [`try_send_arc`](Self::try_send_arc) are both gated on the `ipc`
    /// feature and neither returns a [`MessageError`], so neither can serve.
    ///
    /// Callers must pass an `Arc` built from the *message*, never from a `Box`
    /// containing one. `Box<dyn ActonMessage>` itself satisfies the
    /// `ActonMessage` blanket impl, so an `Arc::new(the_box)` would double-wrap
    /// the payload and every handler's downcast would fail while the message
    /// still looked correct in logs.
    ///
    /// # Errors
    ///
    /// As [`try_send`](Self::try_send).
    pub(crate) fn try_send_dyn(
        &self,
        message: Arc<dyn ActonMessage + Send + Sync>,
    ) -> impl Future<Output = Result<(), MessageError>> + '_ {
        self.send_payload(
            Span::none(),
            Payload::Shared(message),
            std::convert::identity,
        )
    }

    fn send_payload<'a, T: 'a>(
        &'a self,
        span: Span,
        message: Payload,
        finish: impl FnOnce(DeliveryResult) -> T + 'a,
    ) -> impl Future<Output = T> + 'a {
        let target = self
            .recipient_address
            .as_ref()
            .unwrap_or(&self.return_address);
        let guard = span.enter();
        match Self::admit(target, &self.cancellation_token, message, || {
            self.reply_to()
        }) {
            Either::Left(result) => Either::Left(ready(finish(result))),
            Either::Right(wait) => {
                // Only a blocked sender needs the span and completion callback
                // across a suspension. Keep both with the blocked envelope.
                drop(guard);
                Either::Right(Box::pin(wait.map(finish).instrument(span)))
            }
        }
    }

    /// Requests have their own span covering both admission and reply.
    pub(crate) fn deliver<'a>(
        recipient: &'a MessageAddress,
        cancellation: &'a CancellationToken,
        message: Payload,
        reply_to: impl FnOnce() -> MessageAddress + 'a,
    ) -> impl Future<Output = DeliveryResult> + 'a {
        match Self::admit(recipient, cancellation, message, reply_to) {
            Either::Left(result) => Either::Left(ready(result)),
            Either::Right(wait) => Either::Right(Box::pin(wait)),
        }
    }

    /// Called on the first poll of a public send. Return the result directly
    /// unless the inbox is full, in which case the waiter owns the original
    /// envelope and rechecks cancellation before trying again.
    fn admit<'a>(
        recipient: &'a MessageAddress,
        cancellation: &'a CancellationToken,
        message: Payload,
        reply_to: impl FnOnce() -> MessageAddress + 'a,
    ) -> Either<DeliveryResult, impl Future<Output = DeliveryResult> + 'a> {
        if cancellation.is_cancelled() {
            return Either::Left(Err(MessageError::Cancelled));
        }

        match recipient.admit(message, reply_to) {
            Delivery::Accepted => Either::Left(Ok(())),
            Delivery::Closed => Either::Left(Err(MessageError::ChannelClosed)),
            Delivery::Full(channel_sender, pending) => Either::Right(async move {
                futures_util::select_biased! {
                    () = cancellation.cancelled().fuse() => Err(MessageError::Cancelled),
                    result = channel_sender.send(pending).fuse() => result.map_err(|_| MessageError::ChannelClosed),
                }
            }),
        }
    }

    /// Sends an Arc-wrapped message asynchronously using this envelope.
    ///
    /// This method is similar to [`send`](OutboundEnvelope::send), but accepts an
    /// already-Arc'd message. This is useful when the message is already wrapped
    /// in an Arc (e.g., from IPC deserialization where Box is converted to Arc).
    ///
    /// # Arguments
    ///
    /// * `message`: An Arc-wrapped message payload to send.
    #[cfg(feature = "ipc")]
    pub async fn send_arc(&self, message: Arc<dyn ActonMessage + Send + Sync>) {
        self.send_message_inner(trace_span!("send_arc"), Payload::Shared(message))
            .await;
    }

    /// Tries to send an Arc-wrapped message without blocking.
    ///
    /// This method is similar to [`send_arc`](OutboundEnvelope::send_arc), but uses
    /// `try_send()`. It returns immediately with an error
    /// if the recipient's channel is full, rather than waiting for capacity.
    ///
    /// This is useful for IPC scenarios where backpressure feedback is needed
    /// rather than blocking the IPC listener.
    ///
    /// # Arguments
    ///
    /// * `message`: An Arc-wrapped message payload to send.
    ///
    /// # Errors
    ///
    /// Returns an error if:
    /// - The recipient's channel is closed
    /// - The recipient's channel is full (backpressure)
    #[cfg(feature = "ipc")]
    #[instrument(skip(self, message), level = "trace")]
    pub fn try_send_arc(
        &self,
        message: Arc<dyn ActonMessage + Send + Sync>,
    ) -> Result<(), crate::common::ipc::IpcError> {
        use crate::common::ipc::IpcError;

        let target = self
            .recipient_address
            .as_ref()
            .unwrap_or(&self.return_address);
        match target.admit(Payload::Shared(message), || self.reply_to()) {
            Delivery::Accepted => Ok(()),
            Delivery::Full(..) => Err(IpcError::TargetBusy),
            Delivery::Closed => Err(IpcError::IoError("Recipient channel is closed".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime::mpsc;

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn only_the_first_reply_reaches_the_private_caller() {
        let (address, answer) = MessageAddress::for_reply();
        let route = OutboundEnvelope::new(address, CancellationToken::new());
        let other = route.clone();
        drop(other.send(0_u32));
        route.try_send(1_u32).await.unwrap();
        assert!(matches!(
            other.try_send(2_u32).await,
            Err(MessageError::ChannelClosed)
        ));
        assert_eq!(answer.await.unwrap().into_value::<u32>().unwrap(), 1);
        assert!(matches!(
            route.try_send(3_u32).await,
            Err(MessageError::ChannelClosed)
        ));
    }

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn a_cancelled_reply_leaves_the_slot_available_until_the_caller_leaves() {
        let (address, mut answer) = MessageAddress::for_reply();
        let token = CancellationToken::new();
        let cancelled = OutboundEnvelope::new(address.clone(), token.clone());
        token.cancel();
        assert!(matches!(
            cancelled.try_send(4_u32).await,
            Err(MessageError::Cancelled)
        ));
        let route = OutboundEnvelope::new(address, CancellationToken::new());
        assert!(futures_util::poll!(&mut answer).is_pending());
        drop(answer);
        assert!(matches!(
            route.try_send(5_u32).await,
            Err(MessageError::ChannelClosed)
        ));
    }

    #[cfg(feature = "ipc")]
    #[test]
    fn an_erased_reply_still_targets_the_private_caller() {
        let (address, answer) = MessageAddress::for_reply();
        let route = OutboundEnvelope::new(address, CancellationToken::new());
        route.try_send_arc(Arc::new(6_u32)).unwrap();
        let reply = answer.now_or_never().unwrap().unwrap();
        assert_eq!(reply.into_value::<u32>().unwrap(), 6);
        assert!(route.try_send_arc(Arc::new(7_u32)).is_err());
    }

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn only_polling_a_send_attempts_admission() {
        let (tx, mut rx) = mpsc::channel(1);
        let cancel = CancellationToken::new();
        let route = OutboundEnvelope::new(
            MessageAddress::new(tx, acton_ern::Ern::default()),
            cancel.clone(),
        );
        drop(route.send(1_u32));
        drop(route.try_send(2_u32));
        assert!(rx.is_empty());

        route.try_send(3_u32).await.unwrap();
        let mut waiting = std::pin::pin!(route.try_send(4_u32));
        assert!(futures_util::poll!(&mut waiting).is_pending());
        cancel.cancel();
        // Both the cancellation and a free slot are observable at the next poll.
        drop(rx.try_recv().unwrap());
        assert!(matches!(waiting.await, Err(MessageError::Cancelled)));
        assert!(rx.is_empty());
    }
}
