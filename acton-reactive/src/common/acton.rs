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

use crate::runtime::sync::CancellationToken;
#[cfg(feature = "ipc")]
use dashmap::DashMap;
use tracing::trace;

use crate::common::acton_inner::ActonInner;
use crate::common::{ActonConfig, ActorHandle, ActorRuntime, Broker};

/// Represents the entry point for initializing the Acton actor system.
///
/// This struct serves as a marker type to initiate the system bootstrap process.
/// The primary ways to use it are via:
/// - [`ActonApp::launch_async()`] - Preferred when in an async context
/// - [`ActonApp::launch()`] - For synchronous contexts (will panic if called from async)
///
/// Creating an `ActonApp` instance directly is typically not necessary; use the launch methods instead.
#[derive(Default, Debug, Clone)]
pub struct ActonApp;

impl ActonApp {
    /// Initializes the Acton actor system asynchronously.
    ///
    /// This is the preferred initialization method when called from within
    /// an async context (e.g., inside a `#[acton_main]` function, a `#[acton_test]`,
    /// or from an async task).
    ///
    /// # Example
    ///
    /// ```rust
    /// use acton_reactive::prelude::*;
    ///
    /// #[acton_main]
    /// async fn main() {
    ///     let mut runtime = ActonApp::launch_async().await;
    ///     // Use runtime...
    ///     runtime.shutdown_all().await.unwrap();
    /// }
    /// ```
    ///
    /// # Returns
    ///
    /// An initialized [`ActorRuntime`] with the broker running.
    pub async fn launch_async() -> ActorRuntime {
        trace!("Starting Acton system initialization (async)");

        let config = ActonConfig::load();
        trace!("Configuration loaded: {:?}", config);

        let mut runtime = ActorRuntime(std::sync::Arc::new(ActonInner {
            executor: Some(crate::runtime::Handle::current()),
            #[cfg(feature = "distributed")]
            nodes: std::sync::Arc::default(),
            broker: ActorHandle::default(),
            roots: std::sync::Arc::default(),
            cancellation_token: CancellationToken::new(),
            config,
            #[cfg(feature = "ipc")]
            ipc_type_registry: std::sync::Arc::new(crate::common::ipc::IpcTypeRegistry::new()),
            #[cfg(feature = "ipc")]
            ipc_actor_registry: std::sync::Arc::new(DashMap::new()),
            #[cfg(feature = "ipc")]
            ipc_subscription_manager: std::sync::Arc::new(parking_lot::RwLock::new(None)),
        }));

        // The broker keeps its original bootstrap context. Publish the final
        // context once, then all actor builders can share it.
        trace!("Initializing broker...");
        let broker = Broker::initialize(runtime.clone()).await;
        std::sync::Arc::make_mut(&mut runtime.0).broker = broker;

        trace!("Acton system initialization complete (async)");
        runtime
    }

    /// Initializes the Acton actor system synchronously.
    ///
    /// The shared Acton runtime keeps the broker and actors alive between
    /// calls to `runtime::block_on`.
    ///
    /// # Panics
    ///
    /// Panics if called from within an existing Acton runtime. Use
    /// [`launch_async()`](Self::launch_async) instead when in an async context.
    ///
    /// # Example
    ///
    /// ```rust
    /// use acton_reactive::prelude::*;
    ///
    /// fn main() {
    ///     let mut runtime = ActonApp::launch();
    ///
    ///     runtime::block_on(runtime.shutdown_all()).unwrap();
    /// }
    /// ```
    ///
    /// # Returns
    ///
    /// An initialized [`ActorRuntime`] with the broker running.
    #[must_use]
    pub fn launch() -> ActorRuntime {
        // Guard: prevent calling from async context
        assert!(
            crate::runtime::Handle::try_current().is_none(),
            "ActonApp::launch() was called from within an Acton runtime. \
             Use ActonApp::launch_async().await instead when in an async context."
        );

        trace!("Starting Acton system initialization (sync)");

        crate::runtime::block_on(Self::launch_async())
    }
}
