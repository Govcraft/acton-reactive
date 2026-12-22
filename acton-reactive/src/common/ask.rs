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

//! Local requests and replies for [`ask`](crate::traits::ActorHandleInterface::ask).
//!
//! # How a reply finds its way home
//!
//! Each call owns a private one-slot inbox. The request carries its
//! sending half as `reply_to`. A handler swaps the recipient and return
//! addresses when it calls `ctx.reply_envelope()`. The reply therefore
//! reaches the right caller even when several requests run concurrently.
//!
//! [`MessageAddress`] creates the private inbox's diagnostic ERN only if
//! someone reads it. Local delivery uses the channel itself. The IPC
//! client needs a correlation table because it shares one connection.
//!
//! # When a request ends without a reply
//!
//! **Channel closure.** [`exchange`] moves the only reply sender into
//! the request. When the actor drops the last copy without replying,
//! the receiver reports end-of-stream. This covers several cases.
//!
//! * The handler returns without replying.
//! * The actor stops before processing the queued request.
//! * The handler panics.
//! * A restart replaces the mailbox holding the request.
//!
//! Dropping the last sender wakes the caller with [`AskError::NoReply`]
//! without waiting for the deadline. A caller that kept a copy of the
//! sender would miss that signal.
//!
//! **The deadline covers delivery and response.** Mailbox admission can
//! stall while a queue is full. Once admitted, the handler might keep the
//! reply address alive or wait on its own mailbox. [`DEFAULT_ASK_TIMEOUT`]
//! bounds both phases together.

use std::any::type_name;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::runtime::mpsc;
use crate::runtime::sync::CancellationToken;
use tracing::{instrument, trace};

use crate::message::{Envelope, MessageAddress, MessageError, OutboundEnvelope};
use crate::traits::{ActonMessage, Request};

/// The reply channel holds one slot, because `ask` awaits exactly one answer.
const REPLY_CHANNEL_CAPACITY: usize = 1;

/// How long [`ask`](crate::traits::ActorHandleInterface::ask) waits before giving up.
///
/// Thirty seconds, matching the IPC client's own default request timeout, so that a
/// local and a remote request behave alike rather than needing two mental models.
///
/// This includes mailbox admission and the wait for the reply. Set a
/// different bound with
/// [`ask_with_timeout`](crate::traits::ActorHandleInterface::ask_with_timeout).
pub const DEFAULT_ASK_TIMEOUT: Duration = Duration::from_secs(30);

/// Why an [`ask`](crate::traits::ActorHandleInterface::ask) did not produce a reply.
///
/// Every variant is a terminal answer: `ask` resolves to one of these rather than
/// waiting indefinitely. The type is `#[non_exhaustive]`, so further variants can be
/// added without a breaking change; match with a `_` arm.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AskError {
    /// The request could never be delivered, because the actor's inbox was already
    /// closed.
    ///
    /// The actor had stopped, or was past the point of accepting messages, before the
    /// request was enqueued. No handler ran, so nothing was left half-done.
    Undeliverable,

    /// Delivery was abandoned because the cancellation token fired.
    ///
    /// The surrounding scope is shutting down. As with
    /// [`Undeliverable`](Self::Undeliverable), the request never reached a handler.
    Cancelled,

    /// The request was delivered, but no reply will ever arrive.
    ///
    /// Every address that could have carried the answer has been dropped. The causes
    /// are indistinguishable from the caller's side, and deliberately not guessed at
    /// here:
    ///
    /// * the handler returned without sending a reply — entirely legal, and what any
    ///   handler ending in `Reply::ready()` does;
    /// * the actor stopped without reaching the request — a stopping actor drains what
    ///   is queued behind its stop signal and then closes its inbox, so a request past
    ///   that boundary is let go;
    /// * the handler panicked before replying;
    /// * the actor was restarted, abandoning the mailbox the request sat in.
    ///
    /// What they share is the only thing a caller can act on: no answer is coming.
    NoReply,

    /// The deadline expired during delivery or while waiting for a reply.
    ///
    /// A full mailbox can delay admission. After admission the actor can
    /// still process the request, even after the caller stops waiting.
    /// Retrying a state change requires a way to recognize duplicates.
    TimedOut {
        /// How long the caller waited before giving up.
        after: Duration,
    },

    /// The handler replied with a type other than the one
    /// [`Request::Response`](crate::traits::Request::Response) names.
    ///
    /// The handler and the [`Request`] implementation disagree. This is reported rather
    /// than silently discarded, because the alternative is an `ask` that looks like a
    /// lost reply for a reason that is really a bug in the actor.
    ///
    /// A remote ask reports the same condition here, with `received` carrying the raw
    /// reply payload. Three causes converge on it across a process boundary — the peer's
    /// handler answered with the wrong type, the peer never registered the reply type and
    /// so sent a diagnostic fallback payload instead, or the two processes disagree about
    /// the type's shape. They are one condition from the caller's side: the answer is not
    /// the answer this request declares.
    UnexpectedReply {
        /// The type the request declares as its reply.
        expected: &'static str,
        /// The reply the handler actually sent, rendered with [`Debug`](fmt::Debug).
        ///
        /// A rendering rather than a type name: the concrete type behind a trait object
        /// cannot be named on stable Rust, and the value identifies the culprit at
        /// least as well. For a remote ask this is the raw payload, which in the
        /// unregistered-reply-type case names the offending type outright.
        received: String,
    },

    /// A peer refused the request before dispatching it, and said why.
    ///
    /// Remote only. The request reached the other process and was turned away there: no
    /// actor by that name, no such registered message type, the target's inbox was full,
    /// the peer was rate-limiting, or the peer was shutting down. **Nothing ran**, so
    /// nothing was left half-done and a retry is safe.
    ///
    /// Distinct from [`Undeliverable`](Self::Undeliverable), which is documented narrowly
    /// as the local condition "the actor's inbox is closed" — untrue of a mistyped actor
    /// name or an unregistered message type, and unable to carry the peer's own code.
    PeerRejected {
        /// The peer's error code, such as `ACTOR_NOT_FOUND` or `UNKNOWN_MESSAGE_TYPE`.
        ///
        /// `None` when the peer reported a failure without one.
        code: Option<String>,
        /// The peer's description of the refusal.
        detail: String,
    },

    /// The connection failed, leaving it unknown whether the request was processed.
    ///
    /// Remote only. The socket closed, I/O failed, or a frame did not parse. Unlike every
    /// other variant this one **cannot say whether the actor ran**: the request may have
    /// been delivered and handled with only the reply lost, or it may never have arrived.
    ///
    /// That uncertainty is the reason this is its own variant rather than being folded
    /// into [`Undeliverable`](Self::Undeliverable) or [`NoReply`](Self::NoReply), both of
    /// which assert something definite about what happened. It is also the distinction
    /// that changes what a caller may safely do next: retrying a non-idempotent request
    /// after this may repeat it.
    TransportFailed {
        /// What the transport reported.
        detail: String,
    },
}

impl fmt::Display for AskError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undeliverable => write!(
                f,
                "the request could not be delivered: the actor's inbox is closed"
            ),
            Self::Cancelled => write!(f, "the request was cancelled before delivery"),
            Self::NoReply => write!(
                f,
                "the request was delivered but no reply will arrive: the handler did not \
                 reply, or the actor stopped, panicked, or was restarted first"
            ),
            Self::TimedOut { after } => write!(
                f,
                "no reply within {after:?}: the actor still holds the request but has \
                 not answered"
            ),
            Self::UnexpectedReply { expected, received } => write!(
                f,
                "the request declares its reply type as `{expected}`, but the handler \
                 sent {received}"
            ),
            Self::PeerRejected {
                code: Some(code),
                detail,
            } => write!(
                f,
                "the peer refused the request before dispatching it ({code}): {detail}"
            ),
            Self::PeerRejected { code: None, detail } => write!(
                f,
                "the peer refused the request before dispatching it: {detail}"
            ),
            Self::TransportFailed { detail } => write!(
                f,
                "the connection failed, so whether the request was processed is unknown: \
                 {detail}"
            ),
        }
    }
}

impl std::error::Error for AskError {}

impl From<MessageError> for AskError {
    /// Maps a delivery failure onto the matching ask failure.
    ///
    /// Only the pre-delivery outcomes are reachable here: once a request is in the
    /// inbox, every later failure surfaces through the reply channel instead.
    fn from(error: MessageError) -> Self {
        match error {
            MessageError::Cancelled => Self::Cancelled,
            _ => Self::Undeliverable,
        }
    }
}

/// Decides what a received reply means, without performing any I/O.
///
/// Separated from the async path so the interesting judgement — did an answer arrive,
/// and is it the answer the request asked for — can be tested by calling a function and
/// comparing a value, with no runtime and no actors. `None` stands for "the reply
/// channel closed", which is how the no-hang guarantee reports itself.
pub fn classify_reply<R>(reply: Option<Arc<dyn ActonMessage + Send + Sync>>) -> Result<R, AskError>
where
    R: ActonMessage + Clone,
{
    let Some(message) = reply else {
        return Err(AskError::NoReply);
    };

    // Check the payload before erasing Debug so a mismatch can still name
    // the actual reply. The normal private inbox has the only copy.
    if !message.as_ref().as_any().is::<R>() {
        return Err(AskError::UnexpectedReply {
            expected: type_name::<R>(),
            received: format!("{message:?}"),
        });
    }
    let reply: Arc<dyn std::any::Any + Send + Sync> = message;
    Ok(Arc::unwrap_or_clone(
        reply.downcast::<R>().expect("reply type checked above"),
    ))
}

/// Sends `request` to `recipient` and awaits its reply, giving up after `timeout`.
///
/// The deadline covers the whole exchange, delivery included: a full inbox makes
/// delivery itself wait, and a caller asked for a bound on the operation rather than on
/// one phase of it.
#[instrument(
    skip(request, recipient, cancellation_token),
    fields(request_type = type_name::<R>())
)]
pub async fn send_request<R>(
    recipient: MessageAddress,
    cancellation_token: CancellationToken,
    request: R,
    timeout: Duration,
) -> Result<R::Response, AskError>
where
    R: Request,
{
    crate::runtime::time::timeout(
        timeout,
        exchange::<R>(recipient, cancellation_token, request),
    )
    .await
    .unwrap_or(Err(AskError::TimedOut { after: timeout }))
}

/// Performs the request/reply exchange, with no deadline of its own.
///
/// [`send_request`] applies a single deadline to mailbox admission and the reply.
async fn exchange<R>(
    recipient: MessageAddress,
    cancellation_token: CancellationToken,
    request: R,
) -> Result<R::Response, AskError>
where
    R: Request,
{
    let (reply_sender, mut reply_receiver) = mpsc::channel::<Envelope>(REPLY_CHANNEL_CAPACITY);

    // Move the only reply sender into the request. Keeping a copy
    // through the receive would hide a handler that never replies.
    let reply_address = MessageAddress::for_reply(reply_sender);
    let envelope = Envelope::new(Arc::new(request), reply_address, recipient.clone());
    OutboundEnvelope::deliver(recipient.channel(), &cancellation_token, envelope).await?;

    let reply = reply_receiver.recv().await.map(|envelope| envelope.message);
    trace!(replied = reply.is_some(), "ask completed");

    classify_reply::<R::Response>(reply)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct Count {
        value: usize,
    }

    #[derive(Debug, Clone)]
    struct SomethingElse;

    /// A closed reply channel is the signal that no answer is coming. This is the case
    /// that makes `ask` terminate rather than hang, so it is asserted directly and not
    /// only through the actor tests.
    #[test]
    fn a_closed_reply_channel_is_reported_as_no_reply() {
        let outcome = classify_reply::<Count>(None);
        assert_eq!(outcome, Err(AskError::NoReply));
    }

    #[test]
    fn a_reply_of_the_declared_type_is_returned_to_the_caller() {
        let reply: Arc<dyn ActonMessage + Send + Sync> = Arc::new(Count { value: 7 });
        let outcome = classify_reply::<Count>(Some(reply));
        assert_eq!(outcome, Ok(Count { value: 7 }));
    }

    #[test]
    fn extracting_a_shared_reply_leaves_other_owners_intact() {
        let shared = Arc::new(vec![7_u8; 256]);
        let mut received = classify_reply::<Vec<u8>>(Some(shared.clone())).unwrap();
        received[0] = 42;
        assert_eq!(shared[0], 7);
    }

    /// A handler answering with the wrong type must not be mistaken for a lost reply.
    #[test]
    fn a_reply_of_another_type_is_reported_rather_than_discarded() {
        let reply: Arc<dyn ActonMessage + Send + Sync> = Arc::new(SomethingElse);

        match classify_reply::<Count>(Some(reply)) {
            Err(AskError::UnexpectedReply { expected, received }) => {
                assert!(
                    expected.ends_with("Count"),
                    "the expected type should name the declared reply, got `{expected}`"
                );
                assert!(
                    received.contains("SomethingElse"),
                    "the rendering should identify what was actually sent, got `{received}`"
                );
            }
            other => panic!("expected UnexpectedReply, got {other:?}"),
        }
    }

    /// Delivery failures happen before any handler runs, so they must not be flattened
    /// into `NoReply`: the caller can tell "never ran" from "ran, said nothing".
    #[test]
    fn delivery_failures_keep_their_identity() {
        assert_eq!(AskError::from(MessageError::Cancelled), AskError::Cancelled);
        assert_eq!(
            AskError::from(MessageError::ChannelClosed),
            AskError::Undeliverable
        );
        assert_eq!(
            AskError::from(MessageError::SendFailed("closed".to_owned())),
            AskError::Undeliverable
        );
    }

    #[test]
    fn every_variant_describes_itself() {
        let variants = [
            AskError::Undeliverable,
            AskError::Cancelled,
            AskError::NoReply,
            AskError::UnexpectedReply {
                expected: "Count",
                received: "SomethingElse".to_owned(),
            },
        ];

        for variant in variants {
            assert!(
                !variant.to_string().is_empty(),
                "{variant:?} must render a message"
            );
        }
    }
}
