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
use std::hash::{Hash, Hasher}; // Import Hash and Hasher
use std::sync::Arc;

use futures_util::FutureExt;
use tracing::{error, instrument, trace};

use crate::common::{ActorSender, Envelope, MessageError};
use crate::message::message_address::MessageAddress;
use crate::runtime::mpsc::error::TrySendError;
use crate::runtime::sync::CancellationToken;
use crate::traits::ActonMessage;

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

// Note: The PartialEq impl for MessageAddress is defined here, but ideally should be
// in message_address.rs if it's generally applicable. Assuming it's needed here for now.
/// Implements equality comparison for `MessageAddress` based on the sender's `Ern`.
impl PartialEq for MessageAddress {
    fn eq(&self, other: &Self) -> bool {
        self.sender == other.sender // Compare based on Ern
    }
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
        self.return_address.sender.hash(state);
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
        trace!(sender = %return_address.sender, "Creating new OutboundEnvelope");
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
        trace!(sender = %return_address.sender, recipient = %recipient_address.sender, "Creating new OutboundEnvelope with recipient");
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
            envelope.send_message_inner(Arc::new(message)).await;
        });
        Ok(())
    }

    pub(crate) async fn send_message_inner(&self, message: Arc<dyn ActonMessage + Send + Sync>) {
        if let Err(error) = self.try_send_dyn(message).await {
            error!(sender = %self.return_address.sender, %error, "Message delivery failed");
        }
    }

    /// Sends a message asynchronously using this envelope.
    ///
    /// This method takes the message payload, wraps it in an `Arc`, and calls the
    /// internal `send_message_inner` to dispatch it to the recipient's channel.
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
    #[instrument(skip(self, message), level = "trace", fields(message_type = std::any::type_name_of_val(&message)))]
    pub async fn send(&self, message: impl ActonMessage + 'static) {
        // Arc the message and call the internal async sender.
        self.send_message_inner(Arc::new(message)).await;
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
    #[instrument(skip(self, message), level = "trace", fields(message_type = std::any::type_name_of_val(&message)))]
    pub async fn try_send(&self, message: impl ActonMessage + 'static) -> Result<(), MessageError> {
        self.try_send_dyn(Arc::new(message)).await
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
    pub(crate) async fn try_send_dyn(
        &self,
        message: Arc<dyn ActonMessage + Send + Sync>,
    ) -> Result<(), MessageError> {
        // Determine the target address: recipient if Some, otherwise return_address.
        let target_address = self
            .recipient_address
            .as_ref()
            .unwrap_or(&self.return_address);

        let envelope = Envelope::new(message, self.return_address.clone(), target_address.clone());
        Self::deliver(&target_address.address, &self.cancellation_token, envelope).await
    }

    pub(crate) async fn deliver(
        channel_sender: &ActorSender,
        cancellation: &CancellationToken,
        envelope: Envelope,
    ) -> Result<(), MessageError> {
        if cancellation.is_cancelled() {
            return Err(MessageError::Cancelled);
        }

        // Only allocate a waiter when the inbox is full. The failed attempt
        // gives back the entire envelope, so the payload is never cloned.
        match channel_sender.try_send(envelope) {
            Ok(()) => Ok(()),
            Err(TrySendError::Closed(_)) => Err(MessageError::ChannelClosed),
            Err(TrySendError::Full(pending)) => Box::pin(async move {
                futures_util::select_biased! {
                    () = cancellation.cancelled().fuse() => Err(MessageError::Cancelled),
                    result = channel_sender.send(pending).fuse() => result.map_err(|_| MessageError::ChannelClosed),
                }
            }).await,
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
    #[instrument(skip(self, message), level = "trace")]
    pub async fn send_arc(&self, message: Arc<dyn ActonMessage + Send + Sync>) {
        self.send_message_inner(message).await;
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
        let envelope = Envelope::new(message, self.return_address.clone(), target.clone());
        match target.address.try_send(envelope) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(IpcError::TargetBusy),
            Err(TrySendError::Closed(_)) => {
                Err(IpcError::IoError("Recipient channel is closed".into()))
            }
        }
    }
}
