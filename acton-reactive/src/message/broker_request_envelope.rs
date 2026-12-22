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

use std::fmt::Debug; // Import Debug explicitly
use std::sync::Arc;

use tracing::trace;

use crate::message::BrokerRequest;
use crate::traits::ActonMessage;

/// A shared message with no routing metadata.
///
/// An actor receiving this envelope directly unwraps one layer before
/// dispatch. Ordinary broadcasts share the payload directly. Broadcasting
/// this wrapper as a message preserves the wrapper for its subscribers.
#[derive(Debug, Clone)]
pub struct BrokerRequestEnvelope {
    /// The original message payload being broadcast, shared via an `Arc`.
    pub message: Arc<dyn ActonMessage + Send + Sync + 'static>,
}

/// Enables converting a [`BrokerRequest`] directly into a [`BrokerRequestEnvelope`].
impl From<BrokerRequest> for BrokerRequestEnvelope {
    /// Extracts the message payload from a `BrokerRequest`.
    ///
    /// # Arguments
    ///
    /// * `value`: The `BrokerRequest` to convert.
    ///
    /// # Returns
    ///
    /// A new `BrokerRequestEnvelope` containing only the message payload (`Arc`)
    /// from the original request.
    #[inline]
    fn from(value: BrokerRequest) -> Self {
        trace!(
            "Converting BrokerRequest to BrokerRequestEnvelope for message type: {}",
            value.message_type_name
        );
        Self {
            message: value.message, // Move the Arc from the request
        }
    }
}

impl BrokerRequestEnvelope {
    /// Creates a new `BrokerRequestEnvelope` wrapping the given message.
    ///
    /// This constructor takes a concrete message `M`, wraps it in an `Arc`, and
    /// stores it in the envelope. This is typically used internally or in testing
    /// scenarios where a `BrokerRequestEnvelope` needs to be created directly.
    ///
    /// # Type Parameters
    ///
    /// * `M`: The concrete type of the message. Must implement [`ActonMessage`]
    ///   and be `Send + Sync + 'static`.
    ///
    /// # Arguments
    ///
    /// * `message`: The message instance to wrap.
    ///
    /// # Returns
    ///
    /// A new `BrokerRequestEnvelope`.
    pub fn new<M: ActonMessage + Send + Sync + 'static>(message: M) -> Self {
        let message_arc = Arc::new(message);
        trace!(message_type = %std::any::type_name::<M>(), "Creating new BrokerRequestEnvelope");
        Self {
            message: message_arc,
        }
    }
}
