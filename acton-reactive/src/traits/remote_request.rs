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

//! Typed requests that cross a transport boundary.

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::traits::Request;

/// A [`Request`] that can also be asked of an actor in **another process**.
///
/// [`Request`] alone is enough to [`ask`](crate::traits::ActorHandleInterface::ask) a local
/// actor, because a local reply travels as a `dyn` message over an in-process channel and
/// never needs a wire form. Crossing a process boundary does need one, in both directions —
/// hence the extra bounds here rather than on `Request`, which would tax every local-only
/// caller for a capability they never use.
///
/// # Why this is a separate trait
///
/// So that asking a remote actor for something unserializable is a **compile error** rather
/// than a call that appears to work and cannot. A message that only implements `Request` can
/// be asked of a local handle and nowhere else, and the compiler says so at the call site.
///
/// # Stable wire names
///
/// The sender and receiver agree on `MESSAGE_TYPE` independently of Rust
/// module paths. For Unix IPC, register the request under this name and
/// register its reply type too. For a network peer, expose this request
/// on the intended actor. The typed export encodes the response directly.
///
/// # Example
///
/// ```rust
/// # #[cfg(any(feature = "ipc", feature = "distributed"))] {
/// use acton_reactive::prelude::*;
///
/// #[acton_message(wire)]
/// struct GetCount;
///
/// #[acton_message(wire)]
/// struct Count {
///     value: usize,
/// }
///
/// impl Request for GetCount {
///     type Response = Count;
/// }
///
/// impl RemoteRequest for GetCount {
///     const MESSAGE_TYPE: &'static str = "GetCount";
/// }
/// # }
/// ```
///
/// `#[acton_message(wire)]` adds the `serde` derives; it does not register the type, which
/// stays an explicit step on whichever side receives the message.
pub trait RemoteRequest: Request + Serialize
where
    Self::Response: DeserializeOwned,
{
    /// The name this message is registered under on the peer.
    ///
    /// Both transports use this value for dispatch.
    const MESSAGE_TYPE: &'static str;
}
