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

//! IPC-specific types for message serialization and error handling.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Error types for IPC operations.
///
/// These errors can occur during message serialization, deserialization,
/// routing, or transport operations.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum IpcError {
    /// Message type not registered in the type registry.
    ///
    /// Before an IPC message can be deserialized, its type must be registered
    /// with [`IpcTypeRegistry::register`](super::IpcTypeRegistry::register).
    UnknownMessageType(String),

    /// Target actor not found in the actor registry.
    ///
    /// The target actor must be exposed via
    /// [`ActorRuntime::ipc_expose`](crate::common::ActorRuntime::ipc_expose)
    /// before it can receive IPC messages.
    ActorNotFound(String),

    /// Serialization or deserialization failure.
    ///
    /// Contains the underlying error message from the serialization library.
    SerializationError(String),

    /// Target actor's inbox is full.
    ///
    /// The actor's message channel has reached capacity. The sender should
    /// implement backoff and retry logic.
    TargetBusy,

    /// Connection was closed unexpectedly.
    ConnectionClosed,

    /// Protocol error (invalid frame, unsupported version, etc.).
    ProtocolError(String),

    /// Socket or I/O error.
    IoError(String),

    /// Request timeout exceeded.
    Timeout,

    /// Rate limit exceeded for connection.
    ///
    /// The connection has exceeded its allowed request rate. The client should
    /// implement backoff and retry logic or reduce request frequency.
    RateLimited {
        /// Time in milliseconds until the rate limit resets.
        retry_after_ms: u64,
    },

    /// Server is shutting down.
    ///
    /// The server is gracefully shutting down and not accepting new requests.
    ShuttingDown,

    /// The server refused the connection because it is at its connection limit.
    ///
    /// The server accepted the socket, then declined to service it because
    /// `max_connections` concurrent connections were already established. The
    /// server writes this error before closing, so the client observes the
    /// cause rather than a bare broken pipe.
    ///
    /// Raise [`IpcLimitsConfig::max_connections`](super::IpcLimitsConfig::max_connections)
    /// to admit more concurrent connections.
    ConnectionLimitReached {
        /// The server's configured maximum concurrent connections.
        limit: usize,
    },

    /// Unsupported protocol version.
    ///
    /// The client sent a message with a protocol version that this server
    /// doesn't support. The client should negotiate a compatible version.
    UnsupportedProtocolVersion {
        /// The protocol version received from the client.
        received: u8,
        /// The minimum protocol version this server supports.
        min_supported: u8,
        /// The maximum protocol version this server supports.
        max_supported: u8,
    },
}

/// Machine-readable [`IpcResponse::error_code`] for a connection the server
/// refused because it was at its concurrent-connection limit.
///
/// Exposed so non-Rust clients can recognise the rejection on the wire.
pub const CONNECTION_LIMIT_REACHED_CODE: &str = "CONNECTION_LIMIT_REACHED";

/// Reserved [`IpcResponse::correlation_id`] for server-initiated, connection-level
/// rejections.
///
/// A connection-level rejection is written before the client has sent anything, so
/// there is no client correlation id to echo. This sentinel marks the response as
/// belonging to the connection itself rather than to any request. It cannot collide
/// with a real correlation id, which is always a generated `TypeID` (`req_01h9…`).
pub const CONNECTION_REJECTED_CORRELATION_ID: &str = "__acton_connection_rejected__";

/// The listener's message when a request was dispatched but the actor never replied.
///
/// The handler returned without using its reply envelope — entirely legal — so the
/// listener's response proxy closed empty. The listener reports this with the `IO_ERROR`
/// code, which is shared with genuine I/O failures, so the message is the only thing that
/// separates "the handler said nothing" from "the socket broke". Those mean very different
/// things to a caller: the first is definite (nothing is coming, nothing was half-done),
/// the second leaves it unknown whether the request was processed at all.
///
/// It is a constant so the two sides cannot drift: the listener writes it and
/// [`RemoteActorRef::ask`] reads it to report
/// [`AskError::NoReply`](crate::common::AskError::NoReply) rather than
/// [`AskError::TransportFailed`](crate::common::AskError::TransportFailed), matching what a
/// local `ask` returns in exactly this situation.
///
/// The existing `IO_ERROR` code is deliberately left alone; a client already matching on it
/// would break if this case were given a code of its own.
///
/// [`RemoteActorRef::ask`]: crate::common::ipc::RemoteActorRef::ask
pub const NO_REPLY_MESSAGE: &str = "Response channel closed without receiving a response";

impl fmt::Display for IpcError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownMessageType(t) => write!(f, "Unknown message type: {t}"),
            Self::ActorNotFound(a) => write!(f, "Actor not found: {a}"),
            Self::SerializationError(e) => write!(f, "Serialization error: {e}"),
            Self::TargetBusy => write!(f, "Target actor inbox is full"),
            Self::ConnectionClosed => write!(f, "Connection closed"),
            Self::ProtocolError(e) => write!(f, "Protocol error: {e}"),
            Self::IoError(e) => write!(f, "I/O error: {e}"),
            Self::Timeout => write!(f, "Request timeout"),
            Self::RateLimited { retry_after_ms } => {
                write!(f, "Rate limit exceeded, retry after {retry_after_ms}ms")
            }
            Self::ShuttingDown => write!(f, "Server is shutting down"),
            Self::ConnectionLimitReached { limit } => {
                write!(
                    f,
                    "Server refused the connection: connection limit reached ({limit} concurrent connections)"
                )
            }
            Self::UnsupportedProtocolVersion {
                received,
                min_supported,
                max_supported,
            } => {
                write!(
                    f,
                    "Unsupported protocol version {received:#04x}, supported range: {min_supported:#04x}-{max_supported:#04x}"
                )
            }
        }
    }
}

impl std::error::Error for IpcError {}

impl From<serde_json::Error> for IpcError {
    fn from(err: serde_json::Error) -> Self {
        Self::SerializationError(err.to_string())
    }
}

impl From<std::io::Error> for IpcError {
    fn from(err: std::io::Error) -> Self {
        Self::IoError(err.to_string())
    }
}

/// Inbound IPC message envelope.
///
/// This is the standard format for messages sent to an acton-reactive application
/// from external processes. The envelope contains all metadata needed to route
/// and deserialize the message.
///
/// # Wire Format
///
/// When serialized to JSON:
///
/// ```json
/// {
///   "correlation_id": "req_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "target": "price_service",
///   "message_type": "PriceUpdate",
///   "payload": { "symbol": "AAPL", "price": 150.25 },
///   "expects_reply": true,
///   "response_timeout_ms": 5000
/// }
/// ```
///
/// # Fields
///
/// - `correlation_id`: Unique identifier for request-response correlation.
///   Uses MTI format (e.g., `req_<uuid_v7>`) for time-ordered, unique IDs.
///
/// - `target`: The logical name of the target actor (as registered via
///   [`ActorRuntime::ipc_expose`](crate::common::ActorRuntime::ipc_expose)),
///   or a full ERN string for direct addressing.
///
/// - `message_type`: The registered type name used to look up the deserializer
///   in [`IpcTypeRegistry`](super::IpcTypeRegistry).
///
/// - `payload`: The serialized message data as a JSON value.
///
/// - `expects_reply` (optional): Whether the client expects a response from the
///   actor. When `true`, the IPC listener will wait for the actor to send a
///   reply using `reply_envelope.send()` and forward it back to the client.
///   Defaults to `false` for fire-and-forget messages.
///
/// - `response_timeout_ms` (optional): Maximum time in milliseconds to wait for
///   a response when `expects_reply` is `true`. Defaults to 30000 (30 seconds).
///   If the timeout expires, an error response is returned.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcEnvelope {
    /// Correlation ID for request-response tracking (MTI format recommended).
    pub correlation_id: String,

    /// Target actor (logical name or ERN string).
    pub target: String,

    /// Message type name (for deserialization lookup).
    pub message_type: String,

    /// Serialized payload.
    pub payload: serde_json::Value,

    /// Whether the client expects a response from the actor.
    ///
    /// When `true`, the IPC listener creates a temporary channel to receive
    /// the actor's response and waits for it (up to `response_timeout_ms`).
    /// The actor should use `reply_envelope.send(response)` to send the reply.
    ///
    /// Defaults to `false` for fire-and-forget messages.
    #[serde(default)]
    pub expects_reply: bool,

    /// Whether the client expects a streaming response (multiple messages).
    ///
    /// When `true`, the IPC listener creates a channel to receive multiple
    /// responses from the actor, forwarding each as a stream frame. The stream
    /// ends when the actor sends a message with `is_final: true` or the
    /// timeout expires.
    ///
    /// Mutually exclusive with `expects_reply` - if both are set, `expects_stream`
    /// takes precedence.
    ///
    /// Defaults to `false`.
    #[serde(default)]
    pub expects_stream: bool,

    /// Maximum time in milliseconds to wait for a response or stream completion.
    ///
    /// For `expects_reply`: time to wait for a single response.
    /// For `expects_stream`: time to wait for the stream to complete (all frames).
    ///
    /// Defaults to 30000 (30 seconds).
    #[serde(default = "default_response_timeout")]
    pub response_timeout_ms: u64,
}

/// Default response timeout: 30 seconds.
const fn default_response_timeout() -> u64 {
    30_000
}

impl IpcEnvelope {
    /// Creates a new fire-and-forget IPC envelope with a generated correlation ID.
    ///
    /// Uses the MTI crate to generate a unique, time-ordered correlation ID
    /// in the format `req_<uuid_v7>`. This creates a fire-and-forget message
    /// that does not expect a reply.
    ///
    /// # Arguments
    ///
    /// * `target` - The logical name or ERN of the target actor.
    /// * `message_type` - The registered type name of the message.
    /// * `payload` - The serialized message payload.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let envelope = IpcEnvelope::new(
    ///     "price_service",
    ///     "PriceUpdate",
    ///     serde_json::json!({ "symbol": "AAPL", "price": 150.25 }),
    /// );
    /// ```
    #[must_use]
    pub fn new(
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
    ) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "req".create_type_id::<V7>().to_string(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: false,
            expects_stream: false,
            response_timeout_ms: default_response_timeout(),
        }
    }

    /// Creates a new request-response IPC envelope with a generated correlation ID.
    ///
    /// Uses the MTI crate to generate a unique, time-ordered correlation ID
    /// in the format `req_<uuid_v7>`. This creates a request that expects a
    /// reply from the target actor.
    ///
    /// The actor should use `reply_envelope.send(response)` in their handler
    /// to send a reply back to the IPC client.
    ///
    /// # Arguments
    ///
    /// * `target` - The logical name or ERN of the target actor.
    /// * `message_type` - The registered type name of the message.
    /// * `payload` - The serialized message payload.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let envelope = IpcEnvelope::new_request(
    ///     "price_service",
    ///     "GetPrice",
    ///     serde_json::json!({ "symbol": "AAPL" }),
    /// );
    /// // The IPC listener will wait for the actor's response
    /// ```
    #[must_use]
    pub fn new_request(
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
    ) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "req".create_type_id::<V7>().to_string(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: true,
            expects_stream: false,
            response_timeout_ms: default_response_timeout(),
        }
    }

    /// Creates a new request-response IPC envelope with a custom timeout.
    ///
    /// # Arguments
    ///
    /// * `target` - The logical name or ERN of the target actor.
    /// * `message_type` - The registered type name of the message.
    /// * `payload` - The serialized message payload.
    /// * `timeout_ms` - Maximum time in milliseconds to wait for a response.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let envelope = IpcEnvelope::new_request_with_timeout(
    ///     "price_service",
    ///     "GetPrice",
    ///     serde_json::json!({ "symbol": "AAPL" }),
    ///     5000, // 5 second timeout
    /// );
    /// ```
    #[must_use]
    pub fn new_request_with_timeout(
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
        timeout_ms: u64,
    ) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "req".create_type_id::<V7>().to_string(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: true,
            expects_stream: false,
            response_timeout_ms: timeout_ms,
        }
    }

    /// Creates a new streaming request IPC envelope.
    ///
    /// The actor can send multiple responses, each forwarded as a stream frame.
    /// The stream ends when the actor completes or the timeout expires.
    ///
    /// # Arguments
    ///
    /// * `target` - The logical name or ERN of the target actor.
    /// * `message_type` - The registered type name of the message.
    /// * `payload` - The serialized message payload.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let envelope = IpcEnvelope::new_stream_request(
    ///     "search_service",
    ///     "SearchQuery",
    ///     serde_json::json!({ "query": "rust async" }),
    /// );
    /// // The client will receive multiple stream frames
    /// ```
    #[must_use]
    pub fn new_stream_request(
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
    ) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "str".create_type_id::<V7>().to_string(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: false,
            expects_stream: true,
            response_timeout_ms: default_response_timeout(),
        }
    }

    /// Creates a new streaming request IPC envelope with a custom timeout.
    ///
    /// # Arguments
    ///
    /// * `target` - The logical name or ERN of the target actor.
    /// * `message_type` - The registered type name of the message.
    /// * `payload` - The serialized message payload.
    /// * `timeout_ms` - Maximum time in milliseconds to wait for stream completion.
    #[must_use]
    pub fn new_stream_request_with_timeout(
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
        timeout_ms: u64,
    ) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "str".create_type_id::<V7>().to_string(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: false,
            expects_stream: true,
            response_timeout_ms: timeout_ms,
        }
    }

    /// Creates a new IPC envelope with a specified correlation ID (fire-and-forget).
    ///
    /// Use this when you need to control the correlation ID, such as when
    /// forwarding messages or implementing custom correlation schemes.
    #[must_use]
    pub fn with_correlation_id(
        correlation_id: impl Into<String>,
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: false,
            expects_stream: false,
            response_timeout_ms: default_response_timeout(),
        }
    }

    /// Creates a new request-response IPC envelope with a specified correlation ID.
    ///
    /// Use this when you need to control the correlation ID while also expecting
    /// a response from the target actor.
    #[must_use]
    pub fn with_correlation_id_request(
        correlation_id: impl Into<String>,
        target: impl Into<String>,
        message_type: impl Into<String>,
        payload: serde_json::Value,
        timeout_ms: u64,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            target: target.into(),
            message_type: message_type.into(),
            payload,
            expects_reply: true,
            expects_stream: false,
            response_timeout_ms: timeout_ms,
        }
    }

    /// Returns `true` if this envelope expects a reply from the target actor.
    #[must_use]
    pub const fn expects_reply(&self) -> bool {
        self.expects_reply
    }

    /// Returns `true` if this envelope expects a streaming response.
    #[must_use]
    pub const fn expects_stream(&self) -> bool {
        self.expects_stream
    }

    /// Returns the response timeout as a `Duration`.
    #[must_use]
    pub const fn response_timeout(&self) -> std::time::Duration {
        std::time::Duration::from_millis(self.response_timeout_ms)
    }
}

/// IPC response envelope.
///
/// This is the standard format for responses sent back to external processes.
/// The correlation ID matches the original request's correlation ID for
/// request-response pairing.
///
/// # Wire Format
///
/// Success response:
/// ```json
/// {
///   "correlation_id": "req_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "success": true,
///   "payload": { "acknowledged": true }
/// }
/// ```
///
/// Error response:
/// ```json
/// {
///   "correlation_id": "req_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "success": false,
///   "error": "Actor not found: price_service",
///   "error_code": "ACTOR_NOT_FOUND"
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcResponse {
    /// Correlation ID matching the request.
    pub correlation_id: String,

    /// Whether the request was successful.
    pub success: bool,

    /// Error message (if `success` is `false`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    /// Machine-readable error code (if `success` is `false`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,

    /// Response payload (if `success` is `true`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

// ============================================================================
// Streaming Response Types
// ============================================================================

/// A single frame in a streaming response.
///
/// When a client sends a request with `expects_stream: true`, the server
/// responds with a sequence of stream frames. Each frame contains:
/// - A sequence number for ordering
/// - Optional payload data
/// - A flag indicating if this is the final frame
///
/// # Wire Format
///
/// ```json
/// {
///   "correlation_id": "str_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "sequence": 0,
///   "payload": { "result": "item 1" },
///   "is_final": false
/// }
/// ```
///
/// Final frame with no data:
/// ```json
/// {
///   "correlation_id": "str_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "sequence": 3,
///   "is_final": true
/// }
/// ```
///
/// Error frame:
/// ```json
/// {
///   "correlation_id": "str_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "sequence": 2,
///   "error": "Stream processing failed",
///   "error_code": "STREAM_ERROR",
///   "is_final": true
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcStreamFrame {
    /// Correlation ID matching the original stream request.
    pub correlation_id: String,

    /// Sequence number (0-indexed) for ordering frames.
    pub sequence: u32,

    /// Whether this is the final frame in the stream.
    ///
    /// When `true`, no more frames will be sent for this correlation ID.
    #[serde(default)]
    pub is_final: bool,

    /// Error message (if stream encountered an error).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    /// Machine-readable error code (if error occurred).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,

    /// Stream frame payload.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

impl IpcStreamFrame {
    /// Creates a new stream frame with data.
    #[must_use]
    pub fn data(
        correlation_id: impl Into<String>,
        sequence: u32,
        payload: serde_json::Value,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            sequence,
            is_final: false,
            error: None,
            error_code: None,
            payload: Some(payload),
        }
    }

    /// Creates the final frame in a stream (with optional payload).
    #[must_use]
    pub fn final_frame(
        correlation_id: impl Into<String>,
        sequence: u32,
        payload: Option<serde_json::Value>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            sequence,
            is_final: true,
            error: None,
            error_code: None,
            payload,
        }
    }

    /// Creates an error frame that terminates the stream.
    #[must_use]
    pub fn error(
        correlation_id: impl Into<String>,
        sequence: u32,
        error: impl Into<String>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            sequence,
            is_final: true,
            error: Some(error.into()),
            error_code: Some("STREAM_ERROR".to_string()),
            payload: None,
        }
    }

    /// Creates an error frame with a custom error code.
    #[must_use]
    pub fn error_with_code(
        correlation_id: impl Into<String>,
        sequence: u32,
        error_code: impl Into<String>,
        error: impl Into<String>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            sequence,
            is_final: true,
            error: Some(error.into()),
            error_code: Some(error_code.into()),
            payload: None,
        }
    }
}

// ============================================================================
// Broker Subscription Types
// ============================================================================

/// Request to subscribe to broker broadcasts of specific message types.
///
/// When an IPC client subscribes to message types, any messages of those types
/// that are broadcast via the internal broker will be forwarded to the client
/// as [`IpcPushNotification`] messages.
///
/// # Wire Format
///
/// ```json
/// {
///   "correlation_id": "sub_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "message_types": ["PriceUpdate", "OrderStatus"]
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcSubscribeRequest {
    /// Correlation ID for the subscribe request.
    pub correlation_id: String,

    /// List of message type names to subscribe to.
    ///
    /// These must match the names registered with [`IpcTypeRegistry`](super::IpcTypeRegistry).
    pub message_types: Vec<String>,
}

impl IpcSubscribeRequest {
    /// Creates a new subscribe request with a generated correlation ID.
    ///
    /// Used by IPC clients to create subscription requests.
    #[must_use]
    #[allow(dead_code)]
    pub fn new(message_types: Vec<String>) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "sub".create_type_id::<V7>().to_string(),
            message_types,
        }
    }

    /// Creates a new subscribe request with a specified correlation ID.
    ///
    /// Used by IPC clients to create subscription requests with custom correlation IDs.
    #[must_use]
    #[allow(dead_code)]
    pub fn with_correlation_id(
        correlation_id: impl Into<String>,
        message_types: Vec<String>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            message_types,
        }
    }
}

/// Request to unsubscribe from broker broadcasts of specific message types.
///
/// # Wire Format
///
/// ```json
/// {
///   "correlation_id": "unsub_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "message_types": ["PriceUpdate"]
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcUnsubscribeRequest {
    /// Correlation ID for the unsubscribe request.
    pub correlation_id: String,

    /// List of message type names to unsubscribe from.
    ///
    /// If empty, removes all exact and pattern subscriptions.
    pub message_types: Vec<String>,
}

impl IpcUnsubscribeRequest {
    /// Creates a new unsubscribe request with a generated correlation ID.
    ///
    /// Used by IPC clients to create unsubscription requests.
    #[must_use]
    #[allow(dead_code)]
    pub fn new(message_types: Vec<String>) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "unsub".create_type_id::<V7>().to_string(),
            message_types,
        }
    }

    /// Creates a new unsubscribe request to unsubscribe from all message types.
    ///
    /// Used by IPC clients to unsubscribe from all broker broadcasts.
    #[must_use]
    #[allow(dead_code)]
    pub fn unsubscribe_all() -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "unsub".create_type_id::<V7>().to_string(),
            message_types: Vec::new(),
        }
    }
}

/// Request to subscribe to case-sensitive IPC prefix patterns.
///
/// Patterns consist of a prefix followed by one `*`, or `*` alone.
/// Requires a server running acton-reactive 9.3.0 or later.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcPatternSubscribeRequest {
    /// Correlation ID matching the server response.
    pub correlation_id: String,
    /// Pattern selectors to add. An empty list leaves subscriptions unchanged.
    pub patterns: Vec<String>,
}

impl IpcPatternSubscribeRequest {
    /// Creates a request with an MTI correlation ID.
    #[must_use]
    pub fn new(patterns: Vec<String>) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "psub".create_type_id::<V7>().to_string(),
            patterns,
        }
    }

    /// Creates a request with a caller-provided correlation ID.
    #[must_use]
    pub fn with_correlation_id(correlation_id: impl Into<String>, patterns: Vec<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            patterns,
        }
    }
}

/// Request to unsubscribe from case-sensitive IPC prefix patterns.
///
/// Patterns consist of a prefix followed by one `*`, or `*` alone.
/// Requires a server running acton-reactive 9.3.0 or later.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcPatternUnsubscribeRequest {
    /// Correlation ID matching the server response.
    pub correlation_id: String,
    /// Pattern selectors. An empty unsubscribe list clears patterns only.
    pub patterns: Vec<String>,
}

impl IpcPatternUnsubscribeRequest {
    /// Creates a request with an MTI correlation ID.
    #[must_use]
    pub fn new(patterns: Vec<String>) -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "punsub".create_type_id::<V7>().to_string(),
            patterns,
        }
    }

    /// Creates a request with a caller-provided correlation ID.
    #[must_use]
    pub fn with_correlation_id(correlation_id: impl Into<String>, patterns: Vec<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            patterns,
        }
    }
}

/// Result of a pattern subscription operation.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcPatternSubscriptionResponse {
    /// Correlation ID matching the request.
    pub correlation_id: String,
    /// Whether the operation succeeded.
    pub success: bool,
    /// Failure explanation, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Active pattern selectors after a successful operation.
    pub subscribed_patterns: Vec<String>,
}

impl IpcPatternSubscriptionResponse {
    /// Creates a successful response with the active pattern selectors.
    #[must_use]
    pub fn success(correlation_id: impl Into<String>, subscribed_patterns: Vec<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: true,
            error: None,
            subscribed_patterns,
        }
    }

    /// Creates a failure response. Existing subscriptions are unchanged.
    #[must_use]
    pub fn error(correlation_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: false,
            error: Some(error.into()),
            subscribed_patterns: Vec::new(),
        }
    }
}

/// Push notification sent from server to client for broker subscription forwarding.
///
/// When internal actors broadcast messages via the broker, and an IPC client has
/// subscribed to that message type, the message is forwarded to the client as
/// a push notification.
///
/// # Wire Format
///
/// ```json
/// {
///   "notification_id": "push_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "message_type": "PriceUpdate",
///   "source_actor": "price_service",
///   "payload": { "symbol": "AAPL", "price": 150.25 }
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcPushNotification {
    /// Unique ID for this notification (MTI format).
    pub notification_id: String,

    /// The message type name.
    pub message_type: String,

    /// The source actor that broadcast the message (if known).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_actor: Option<String>,

    /// The serialized message payload.
    pub payload: serde_json::Value,

    /// Timestamp when the message was broadcast (Unix milliseconds).
    pub timestamp_ms: u64,
}

impl IpcPushNotification {
    /// Creates a new push notification.
    #[must_use]
    pub fn new(
        message_type: impl Into<String>,
        source_actor: Option<String>,
        payload: serde_json::Value,
    ) -> Self {
        use mti::prelude::*;
        use std::time::{SystemTime, UNIX_EPOCH};

        let timestamp_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));

        Self {
            notification_id: "push".create_type_id::<V7>().to_string(),
            message_type: message_type.into(),
            source_actor,
            payload,
            timestamp_ms,
        }
    }
}

/// Response to subscribe/unsubscribe requests.
///
/// # Wire Format
///
/// ```json
/// {
///   "correlation_id": "sub_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "success": true,
///   "subscribed_types": ["PriceUpdate", "OrderStatus"]
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcSubscriptionResponse {
    /// Correlation ID matching the request.
    pub correlation_id: String,

    /// Whether the subscription operation succeeded.
    pub success: bool,

    /// Error message if `success` is `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    /// List of message types the client is currently subscribed to after this operation.
    pub subscribed_types: Vec<String>,
}

impl IpcSubscriptionResponse {
    /// Creates a successful subscription response.
    #[must_use]
    pub fn success(correlation_id: impl Into<String>, subscribed_types: Vec<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: true,
            error: None,
            subscribed_types,
        }
    }

    /// Creates an error subscription response.
    #[must_use]
    pub fn error(correlation_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: false,
            error: Some(error.into()),
            subscribed_types: Vec::new(),
        }
    }
}

impl IpcResponse {
    /// Creates a successful response with an optional payload.
    #[must_use]
    pub fn success(correlation_id: impl Into<String>, payload: Option<serde_json::Value>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: true,
            error: None,
            error_code: None,
            payload,
        }
    }

    /// Creates an error response from an [`IpcError`].
    #[must_use]
    pub fn error(correlation_id: impl Into<String>, err: &IpcError) -> Self {
        let (error_code, error_message) = match err {
            IpcError::UnknownMessageType(_) => ("UNKNOWN_MESSAGE_TYPE", err.to_string()),
            IpcError::ActorNotFound(_) => ("ACTOR_NOT_FOUND", err.to_string()),
            IpcError::SerializationError(_) => ("SERIALIZATION_ERROR", err.to_string()),
            IpcError::TargetBusy => ("TARGET_BUSY", err.to_string()),
            IpcError::ConnectionClosed => ("CONNECTION_CLOSED", err.to_string()),
            IpcError::ProtocolError(_) => ("PROTOCOL_ERROR", err.to_string()),
            IpcError::IoError(_) => ("IO_ERROR", err.to_string()),
            IpcError::Timeout => ("TIMEOUT", err.to_string()),
            IpcError::RateLimited { .. } => ("RATE_LIMITED", err.to_string()),
            IpcError::ShuttingDown => ("SHUTTING_DOWN", err.to_string()),
            IpcError::ConnectionLimitReached { .. } => {
                (CONNECTION_LIMIT_REACHED_CODE, err.to_string())
            }
            IpcError::UnsupportedProtocolVersion { .. } => {
                ("UNSUPPORTED_PROTOCOL_VERSION", err.to_string())
            }
        };

        Self {
            correlation_id: correlation_id.into(),
            success: false,
            error: Some(error_message),
            error_code: Some(error_code.to_string()),
            payload: None,
        }
    }

    /// Creates the connection-level rejection sent when the server is at its
    /// concurrent-connection limit.
    ///
    /// The response is written before the client has sent anything, so it carries
    /// [`CONNECTION_REJECTED_CORRELATION_ID`] instead of echoing a request id. The
    /// limit travels as structured payload (`{"limit": N}`) rather than only inside
    /// the human-readable message, so a client can recover it without parsing prose.
    #[must_use]
    pub fn connection_rejected(limit: usize) -> Self {
        let err = IpcError::ConnectionLimitReached { limit };
        Self {
            correlation_id: CONNECTION_REJECTED_CORRELATION_ID.to_string(),
            success: false,
            error: Some(err.to_string()),
            error_code: Some(CONNECTION_LIMIT_REACHED_CODE.to_string()),
            payload: Some(serde_json::json!({ "limit": limit })),
        }
    }

    /// Recovers the typed error from a server-initiated connection-level rejection.
    ///
    /// Returns `None` when this response is a normal request response. Any response
    /// carrying [`CONNECTION_REJECTED_CORRELATION_ID`] yields `Some`, so a rejection
    /// reason introduced by a newer server still reaches the caller as a
    /// [`IpcError::ProtocolError`] rather than being silently dropped.
    ///
    /// A [`IpcError::ConnectionLimitReached`] whose `limit` is 0 means the server
    /// did not report its limit.
    #[must_use]
    pub fn as_connection_rejection(&self) -> Option<IpcError> {
        if self.correlation_id != CONNECTION_REJECTED_CORRELATION_ID {
            return None;
        }

        if self.error_code.as_deref() == Some(CONNECTION_LIMIT_REACHED_CODE) {
            return Some(IpcError::ConnectionLimitReached {
                limit: self.rejection_limit().unwrap_or_default(),
            });
        }

        Some(IpcError::ProtocolError(self.error.clone().unwrap_or_else(
            || "Server refused the connection".to_string(),
        )))
    }

    /// Reads the `limit` field out of a rejection payload.
    fn rejection_limit(&self) -> Option<usize> {
        self.payload
            .as_ref()
            .and_then(|payload| payload.get("limit"))
            .and_then(serde_json::Value::as_u64)
            .and_then(|limit| usize::try_from(limit).ok())
    }

    /// Creates an error response with a custom message.
    #[must_use]
    pub fn error_with_message(
        correlation_id: impl Into<String>,
        error_code: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: false,
            error: Some(message.into()),
            error_code: Some(error_code.into()),
            payload: None,
        }
    }
}

// ============================================================================
// Discovery Types
// ============================================================================

/// Request to discover available actors and message types.
///
/// Clients can use this to query what actors are exposed for IPC access
/// and what message types are registered for deserialization.
///
/// # Wire Format
///
/// ```json
/// {
///   "correlation_id": "disc_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "include_actors": true,
///   "include_message_types": true
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcDiscoverRequest {
    /// Correlation ID for the discovery request.
    pub correlation_id: String,

    /// Whether to include the list of exposed actors in the response.
    #[serde(default = "default_true")]
    pub include_actors: bool,

    /// Whether to include the list of registered message types in the response.
    #[serde(default = "default_true")]
    pub include_message_types: bool,
}

/// Returns `true` for serde default.
const fn default_true() -> bool {
    true
}

impl IpcDiscoverRequest {
    /// Creates a new discovery request with a generated correlation ID.
    ///
    /// By default, includes both actors and message types in the response.
    #[must_use]
    pub fn new() -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "disc".create_type_id::<V7>().to_string(),
            include_actors: true,
            include_message_types: true,
        }
    }

    /// Creates a discovery request for actors only.
    #[must_use]
    pub fn actors_only() -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "disc".create_type_id::<V7>().to_string(),
            include_actors: true,
            include_message_types: false,
        }
    }

    /// Creates a discovery request for message types only.
    #[must_use]
    pub fn message_types_only() -> Self {
        use mti::prelude::*;
        Self {
            correlation_id: "disc".create_type_id::<V7>().to_string(),
            include_actors: false,
            include_message_types: true,
        }
    }

    /// Creates a discovery request with a specified correlation ID.
    #[must_use]
    pub fn with_correlation_id(
        correlation_id: impl Into<String>,
        include_actors: bool,
        include_message_types: bool,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            include_actors,
            include_message_types,
        }
    }
}

impl Default for IpcDiscoverRequest {
    fn default() -> Self {
        Self::new()
    }
}

/// Information about an exposed actor.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ActorInfo {
    /// The logical name used to address this actor via IPC.
    pub name: String,

    /// The actor's full ERN (Entity Resource Name).
    pub ern: String,
}

/// Protocol version information returned in discovery responses.
///
/// Provides clients with information about the server's protocol capabilities.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProtocolVersionInfo {
    /// Current protocol version supported by this server.
    pub current: u8,

    /// Minimum protocol version this server can accept.
    pub min_supported: u8,

    /// Maximum protocol version this server can accept.
    pub max_supported: u8,

    /// Human-readable description of the current version.
    pub description: String,

    /// Protocol capability flags.
    pub capabilities: ProtocolCapabilities,
}

/// Protocol capability flags for discovery responses.
///
/// Uses an enum set internally but serializes to a boolean field format
/// for wire compatibility.
#[derive(Clone, Debug, Default)]
pub struct ProtocolCapabilities {
    /// Set of supported capabilities.
    capabilities: std::collections::HashSet<crate::common::ipc::protocol::ProtocolCapability>,
}

impl ProtocolCapabilities {
    /// Create a new empty capabilities set.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Create capabilities with all features enabled.
    #[must_use]
    pub fn all() -> Self {
        use crate::common::ipc::protocol::ProtocolCapability;
        Self::with_capabilities([
            ProtocolCapability::MessagePack,
            ProtocolCapability::Streaming,
            ProtocolCapability::Push,
            ProtocolCapability::Discovery,
        ])
    }

    /// Create capabilities from an iterator of capability enums.
    #[must_use]
    pub fn with_capabilities<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = crate::common::ipc::protocol::ProtocolCapability>,
    {
        Self {
            capabilities: iter.into_iter().collect(),
        }
    }

    /// Add a capability.
    pub fn insert(&mut self, capability: crate::common::ipc::protocol::ProtocolCapability) {
        self.capabilities.insert(capability);
    }

    /// Check if `MessagePack` is supported.
    #[must_use]
    pub fn messagepack(&self) -> bool {
        use crate::common::ipc::protocol::ProtocolCapability;
        self.capabilities.contains(&ProtocolCapability::MessagePack)
    }

    /// Check if streaming is supported.
    #[must_use]
    pub fn streaming(&self) -> bool {
        use crate::common::ipc::protocol::ProtocolCapability;
        self.capabilities.contains(&ProtocolCapability::Streaming)
    }

    /// Check if push notifications are supported.
    #[must_use]
    pub fn push(&self) -> bool {
        use crate::common::ipc::protocol::ProtocolCapability;
        self.capabilities.contains(&ProtocolCapability::Push)
    }

    /// Check if discovery is supported.
    #[must_use]
    pub fn discovery(&self) -> bool {
        use crate::common::ipc::protocol::ProtocolCapability;
        self.capabilities.contains(&ProtocolCapability::Discovery)
    }
}

impl Serialize for ProtocolCapabilities {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("ProtocolCapabilities", 4)?;
        state.serialize_field("messagepack", &self.messagepack())?;
        state.serialize_field("streaming", &self.streaming())?;
        state.serialize_field("push", &self.push())?;
        state.serialize_field("discovery", &self.discovery())?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for ProtocolCapabilities {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use crate::common::ipc::protocol::ProtocolCapability;
        use serde::de::{MapAccess, Visitor};

        struct CapabilitiesVisitor;

        impl<'de> Visitor<'de> for CapabilitiesVisitor {
            type Value = ProtocolCapabilities;

            fn expecting(&self, formatter: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                formatter.write_str("a map of capability flags")
            }

            fn visit_map<M>(self, mut map: M) -> Result<Self::Value, M::Error>
            where
                M: MapAccess<'de>,
            {
                let mut caps = ProtocolCapabilities::new();
                while let Some(key) = map.next_key::<&str>()? {
                    let enabled: bool = map.next_value()?;
                    if enabled {
                        match key {
                            "messagepack" => caps.insert(ProtocolCapability::MessagePack),
                            "streaming" => caps.insert(ProtocolCapability::Streaming),
                            "push" => caps.insert(ProtocolCapability::Push),
                            "discovery" => caps.insert(ProtocolCapability::Discovery),
                            _ => {} // Ignore unknown capabilities
                        }
                    }
                }
                Ok(caps)
            }
        }

        deserializer.deserialize_map(CapabilitiesVisitor)
    }
}

/// Response to a discovery request.
///
/// Contains information about available actors and/or registered message types
/// based on what was requested, along with protocol version information.
///
/// # Wire Format
///
/// ```json
/// {
///   "correlation_id": "disc_01h9xz7n2e5p6q8r3t1u2v3w4x",
///   "success": true,
///   "protocol_version": {
///     "current": 2,
///     "min_supported": 1,
///     "max_supported": 2,
///     "description": "v2 (multi-format, streaming, push, discovery)",
///     "capabilities": {
///       "messagepack": true,
///       "streaming": true,
///       "push": true,
///       "discovery": true
///     }
///   },
///   "actors": [
///     { "name": "price_service", "ern": "ern:acton:..." },
///     { "name": "order_service", "ern": "ern:acton:..." }
///   ],
///   "message_types": ["PriceUpdate", "OrderCommand", "TradeExecuted"]
/// }
/// ```
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IpcDiscoverResponse {
    /// Correlation ID matching the request.
    pub correlation_id: String,

    /// Whether the discovery request succeeded.
    pub success: bool,

    /// Error message if `success` is `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,

    /// Protocol version information.
    ///
    /// Always included in successful responses to help clients understand
    /// what protocol features are available.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub protocol_version: Option<ProtocolVersionInfo>,

    /// List of exposed actors (if requested and successful).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actors: Option<Vec<ActorInfo>>,

    /// List of registered message type names (if requested and successful).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_types: Option<Vec<String>>,
}

impl ProtocolVersionInfo {
    /// Creates protocol version info for the current protocol version.
    ///
    /// This is the standard way to include version information in discovery responses.
    #[must_use]
    pub fn current() -> Self {
        use crate::common::ipc::protocol::{
            ProtocolCapability, MAX_SUPPORTED_VERSION, MIN_SUPPORTED_VERSION, PROTOCOL_VERSION,
        };

        #[cfg(not(feature = "ipc-messagepack"))]
        let capabilities = ProtocolCapabilities::with_capabilities([
            ProtocolCapability::Streaming,
            ProtocolCapability::Push,
            ProtocolCapability::Discovery,
        ]);

        #[cfg(feature = "ipc-messagepack")]
        let capabilities = ProtocolCapabilities::with_capabilities([
            ProtocolCapability::Streaming,
            ProtocolCapability::Push,
            ProtocolCapability::Discovery,
            ProtocolCapability::MessagePack,
        ]);

        Self {
            current: PROTOCOL_VERSION,
            min_supported: MIN_SUPPORTED_VERSION,
            max_supported: MAX_SUPPORTED_VERSION,
            description: "v2 (multi-format, streaming, push, discovery)".to_string(),
            capabilities,
        }
    }
}

impl IpcDiscoverResponse {
    /// Creates a successful discovery response with protocol version info.
    #[must_use]
    pub fn success(
        correlation_id: impl Into<String>,
        actors: Option<Vec<ActorInfo>>,
        message_types: Option<Vec<String>>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: true,
            error: None,
            protocol_version: Some(ProtocolVersionInfo::current()),
            actors,
            message_types,
        }
    }

    /// Creates a successful discovery response without protocol version info.
    ///
    /// Use this when responding to v1 clients that don't expect version info.
    #[must_use]
    pub fn success_without_version(
        correlation_id: impl Into<String>,
        actors: Option<Vec<ActorInfo>>,
        message_types: Option<Vec<String>>,
    ) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: true,
            error: None,
            protocol_version: None,
            actors,
            message_types,
        }
    }

    /// Creates an error discovery response.
    #[must_use]
    pub fn error(correlation_id: impl Into<String>, error: impl Into<String>) -> Self {
        Self {
            correlation_id: correlation_id.into(),
            success: false,
            error: Some(error.into()),
            protocol_version: None,
            actors: None,
            message_types: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ipc_envelope_creation() {
        let envelope = IpcEnvelope::new(
            "price_service",
            "PriceUpdate",
            serde_json::json!({ "symbol": "AAPL", "price": 150.25 }),
        );

        assert!(envelope.correlation_id.starts_with("req_"));
        assert_eq!(envelope.target, "price_service");
        assert_eq!(envelope.message_type, "PriceUpdate");
        assert!(!envelope.expects_reply);
        assert_eq!(envelope.response_timeout_ms, 30_000);
    }

    #[test]
    fn test_ipc_envelope_request() {
        let envelope = IpcEnvelope::new_request(
            "price_service",
            "GetPrice",
            serde_json::json!({ "symbol": "AAPL" }),
        );

        assert!(envelope.correlation_id.starts_with("req_"));
        assert_eq!(envelope.target, "price_service");
        assert_eq!(envelope.message_type, "GetPrice");
        assert!(envelope.expects_reply);
        assert_eq!(envelope.response_timeout_ms, 30_000);
    }

    #[test]
    fn test_ipc_envelope_request_with_timeout() {
        let envelope = IpcEnvelope::new_request_with_timeout(
            "price_service",
            "GetPrice",
            serde_json::json!({ "symbol": "AAPL" }),
            5000,
        );

        assert!(envelope.expects_reply);
        assert_eq!(envelope.response_timeout_ms, 5000);
        assert_eq!(
            envelope.response_timeout(),
            std::time::Duration::from_secs(5)
        );
    }

    #[test]
    fn test_ipc_envelope_serialization() {
        let envelope = IpcEnvelope::with_correlation_id(
            "test_123",
            "actor",
            "Ping",
            serde_json::json!({ "value": 42 }),
        );

        let json = serde_json::to_string(&envelope).unwrap();
        let deserialized: IpcEnvelope = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.correlation_id, "test_123");
        assert_eq!(deserialized.target, "actor");
        assert_eq!(deserialized.message_type, "Ping");
        assert!(!deserialized.expects_reply);
    }

    #[test]
    fn test_ipc_envelope_deserialization_defaults() {
        // Test that expects_reply defaults to false when not present in JSON
        let json = r#"{
            "correlation_id": "test_123",
            "target": "actor",
            "message_type": "Ping",
            "payload": {}
        }"#;

        let deserialized: IpcEnvelope = serde_json::from_str(json).unwrap();
        assert!(!deserialized.expects_reply);
        assert_eq!(deserialized.response_timeout_ms, 30_000);
    }

    #[test]
    fn test_ipc_envelope_deserialization_with_expects_reply() {
        let json = r#"{
            "correlation_id": "test_123",
            "target": "actor",
            "message_type": "Query",
            "payload": {"q": "test"},
            "expects_reply": true,
            "response_timeout_ms": 5000
        }"#;

        let deserialized: IpcEnvelope = serde_json::from_str(json).unwrap();
        assert!(deserialized.expects_reply);
        assert_eq!(deserialized.response_timeout_ms, 5000);
    }

    #[test]
    fn test_ipc_response_success() {
        let response = IpcResponse::success("test_123", Some(serde_json::json!({ "ok": true })));

        assert!(response.success);
        assert!(response.error.is_none());
        assert!(response.payload.is_some());
    }

    #[test]
    fn test_ipc_response_error() {
        let err = IpcError::ActorNotFound("test_actor".to_string());
        let response = IpcResponse::error("test_123", &err);

        assert!(!response.success);
        assert_eq!(response.error_code, Some("ACTOR_NOT_FOUND".to_string()));
        assert!(response.error.is_some());
        assert!(response.payload.is_none());
    }

    #[test]
    fn test_ipc_error_display() {
        let err = IpcError::UnknownMessageType("MyMessage".to_string());
        assert_eq!(err.to_string(), "Unknown message type: MyMessage");

        let err = IpcError::TargetBusy;
        assert_eq!(err.to_string(), "Target actor inbox is full");
    }

    // --- Subscription types tests ---

    #[test]
    fn test_ipc_subscribe_request_new() {
        let request =
            IpcSubscribeRequest::new(vec!["PriceUpdate".to_string(), "OrderStatus".to_string()]);

        assert!(request.correlation_id.starts_with("sub_"));
        assert_eq!(request.message_types.len(), 2);
        assert!(request.message_types.contains(&"PriceUpdate".to_string()));
        assert!(request.message_types.contains(&"OrderStatus".to_string()));
    }

    #[test]
    fn test_ipc_subscribe_request_with_correlation_id() {
        let request =
            IpcSubscribeRequest::with_correlation_id("custom_123", vec!["MyMessage".to_string()]);

        assert_eq!(request.correlation_id, "custom_123");
        assert_eq!(request.message_types.len(), 1);
    }

    #[test]
    fn test_ipc_subscribe_request_serialization() {
        let request = IpcSubscribeRequest::with_correlation_id(
            "test_sub",
            vec!["TypeA".to_string(), "TypeB".to_string()],
        );

        let json = serde_json::to_string(&request).unwrap();
        let deserialized: IpcSubscribeRequest = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.correlation_id, "test_sub");
        assert_eq!(deserialized.message_types, request.message_types);
    }

    #[test]
    fn test_ipc_unsubscribe_request_new() {
        let request = IpcUnsubscribeRequest::new(vec!["PriceUpdate".to_string()]);

        assert!(request.correlation_id.starts_with("unsub_"));
        assert_eq!(request.message_types.len(), 1);
    }

    #[test]
    fn test_ipc_unsubscribe_request_unsubscribe_all() {
        let request = IpcUnsubscribeRequest::unsubscribe_all();

        assert!(request.correlation_id.starts_with("unsub_"));
        assert_eq!(request.message_types.len(), 0);
    }

    #[test]
    fn test_ipc_unsubscribe_request_serialization() {
        let request = IpcUnsubscribeRequest::unsubscribe_all();

        let json = serde_json::to_string(&request).unwrap();
        let deserialized: IpcUnsubscribeRequest = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.message_types.len(), 0);
    }

    #[test]
    fn test_ipc_push_notification_new() {
        let notification = IpcPushNotification::new(
            "PriceUpdate",
            Some("price_service".to_string()),
            serde_json::json!({ "symbol": "AAPL", "price": 150.25 }),
        );

        assert!(notification.notification_id.starts_with("push_"));
        assert_eq!(notification.message_type, "PriceUpdate");
        assert_eq!(notification.source_actor, Some("price_service".to_string()));
        assert!(notification.timestamp_ms > 0);
    }

    #[test]
    fn test_ipc_push_notification_no_source() {
        let notification = IpcPushNotification::new(
            "SystemEvent",
            None,
            serde_json::json!({ "event": "startup" }),
        );

        assert_eq!(notification.message_type, "SystemEvent");
        assert!(notification.source_actor.is_none());
    }

    #[test]
    fn test_ipc_push_notification_serialization() {
        let notification = IpcPushNotification::new(
            "TestMessage",
            Some("test_actor".to_string()),
            serde_json::json!({ "data": 123 }),
        );

        let json = serde_json::to_string(&notification).unwrap();
        let deserialized: IpcPushNotification = serde_json::from_str(&json).unwrap();

        assert_eq!(deserialized.message_type, "TestMessage");
        assert_eq!(deserialized.source_actor, Some("test_actor".to_string()));
        assert_eq!(deserialized.payload["data"], 123);
    }

    #[test]
    fn test_ipc_subscription_response_success() {
        let response = IpcSubscriptionResponse::success(
            "sub_123",
            vec!["TypeA".to_string(), "TypeB".to_string()],
        );

        assert!(response.success);
        assert_eq!(response.correlation_id, "sub_123");
        assert!(response.error.is_none());
        assert_eq!(response.subscribed_types.len(), 2);
    }

    #[test]
    fn test_ipc_subscription_response_error() {
        let response = IpcSubscriptionResponse::error("sub_456", "Connection not registered");

        assert!(!response.success);
        assert_eq!(response.correlation_id, "sub_456");
        assert_eq!(
            response.error,
            Some("Connection not registered".to_string())
        );
        assert_eq!(response.subscribed_types.len(), 0);
    }

    #[test]
    fn test_ipc_subscription_response_serialization() {
        let response =
            IpcSubscriptionResponse::success("test_corr", vec!["PriceUpdate".to_string()]);

        let json = serde_json::to_string(&response).unwrap();
        let deserialized: IpcSubscriptionResponse = serde_json::from_str(&json).unwrap();

        assert!(deserialized.success);
        assert_eq!(deserialized.correlation_id, "test_corr");
        assert_eq!(
            deserialized.subscribed_types,
            vec!["PriceUpdate".to_string()]
        );
    }
}
