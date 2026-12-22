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

//! Whether an actor restarts the children it has, and how.
//!
//! The role is part of an actor's type. Only a [`Supervising`] actor has the
//! calls that put a child under a restart engine, and a `Supervising` value
//! cannot be made without a [`SupervisionStrategy`]. So a supervisor whose
//! strategy was forgotten does not compile.

use std::borrow::Borrow;
use std::fmt::Debug;
use std::ops::Deref;

use crate::actor::{Escalation, SupervisionStrategy};
use crate::common::ActorHandle;

mod sealed {
    /// Keeps [`ActorRole`](super::ActorRole) to the roles defined here.
    pub trait Sealed {}

    /// Something only this crate can make, for the calls only it may use.
    #[derive(Debug, Clone, Copy)]
    pub struct Internal(());

    impl Internal {
        pub(crate) const fn new() -> Self {
            Self(())
        }
    }
}

pub use sealed::Internal;

/// What an actor does about the children it has.
///
/// There are two roles: [`Plain`], which every actor has unless it says
/// otherwise, and [`Supervising`]. The trait is sealed.
pub trait ActorRole: sealed::Sealed + Debug + Clone + Send + Sync + 'static {
    /// The handle a running actor of this role is reached through.
    type Handle: Into<ActorHandle> + Borrow<ActorHandle> + Debug + Clone + Send + Sync + 'static;

    #[doc(hidden)]
    fn handle(handle: ActorHandle, internal: Internal) -> Self::Handle;

    /// How this role restarts children, if it does.
    #[doc(hidden)]
    fn supervision(&self) -> Option<&Supervising>;

    /// A role for an actor that only collects handlers and is never started.
    #[doc(hidden)]
    fn for_declaring(internal: Internal) -> Self;
}

/// A role whose actors restart their children.
#[diagnostic::on_unimplemented(
    message = "this actor cannot supervise, because it has no supervision strategy",
    label = "not a supervisor",
    note = "create it with `new_supervisor(SupervisionStrategy::..)`, or give its `ActorConfig` one through `with_supervision_strategy`",
    note = "a function that is handed a supervisor takes a `ManagedActor<_, _, Supervising>`"
)]
pub trait Supervises: ActorRole {}

/// The role of an actor that restarts none of its children.
///
/// It can still start some with
/// [`start_child`](crate::common::ActorHandle::start_child), and they stop when
/// it does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Plain;

impl sealed::Sealed for Plain {}

impl ActorRole for Plain {
    type Handle = ActorHandle;

    fn handle(handle: ActorHandle, _: Internal) -> ActorHandle {
        handle
    }

    fn supervision(&self) -> Option<&Supervising> {
        None
    }

    fn for_declaring(_: Internal) -> Self {
        Self
    }
}

/// The role of an actor that restarts its children, by the strategy it was
/// given.
///
/// There is no default to fall back on, because no strategy is right for
/// children nobody has thought about:
///
/// ```compile_fail,E0277
/// use acton_reactive::prelude::*;
///
/// #[acton_actor]
/// struct Pool;
/// #[acton_message]
/// struct Hire;
///
/// fn wire(app: &mut ActorRuntime) {
///     let mut pool = app.new_actor::<Pool>();
///     pool.mutate_on::<Hire>(|pool, _| {
///         let name = ActorConfig::for_supervised_child("worker", pool.handle().clone(), None);
///         let worker = |_: &mut ManagedActor<Idle, Pool>| {};
///         let hired = pool.supervise_deferred(name.unwrap(), worker);
///         Reply::ready()
///     });
/// }
/// ```
///
/// Naming one is all it takes:
///
/// ```
/// use acton_reactive::prelude::*;
///
/// #[acton_actor]
/// struct Pool;
/// #[acton_message]
/// struct Hire;
///
/// fn wire(app: &mut ActorRuntime) {
///     let mut pool = app.new_supervisor::<Pool>(SupervisionStrategy::OneForOne);
///     pool.mutate_on::<Hire>(|pool, _| {
///         let name = ActorConfig::for_supervised_child("worker", pool.handle().clone(), None);
///         let worker = |_: &mut ManagedActor<Idle, Pool>| {};
///         let hired = pool.supervise_deferred(name.unwrap(), worker);
///         Reply::ready()
///     });
/// }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Supervising {
    strategy: SupervisionStrategy,
    escalation: Escalation,
}

impl Supervising {
    /// A role that restarts children by this strategy.
    #[must_use]
    pub const fn by(strategy: SupervisionStrategy) -> Self {
        Self {
            strategy,
            escalation: Escalation::NotifyParent,
        }
    }

    /// The same role with another answer to a child that keeps failing.
    #[must_use]
    pub(crate) const fn escalating(self, escalation: Escalation) -> Self {
        Self { escalation, ..self }
    }

    /// Which children are restarted when one of them ends.
    #[must_use]
    pub const fn strategy(&self) -> SupervisionStrategy {
        self.strategy
    }

    /// What happens when a child has used up its restarts.
    #[must_use]
    pub const fn escalation(&self) -> Escalation {
        self.escalation
    }
}

impl sealed::Sealed for Supervising {}

impl Supervises for Supervising {}

impl ActorRole for Supervising {
    type Handle = SupervisorHandle;

    fn handle(handle: ActorHandle, _: Internal) -> SupervisorHandle {
        SupervisorHandle(handle)
    }

    fn supervision(&self) -> Option<&Supervising> {
        Some(self)
    }

    fn for_declaring(_: Internal) -> Self {
        // Never consulted: only the handlers of such an actor are kept, and
        // whoever follows them brings a strategy of its own.
        Self::by(SupervisionStrategy::OneForOne)
    }
}

/// A handle to a running actor that supervises.
///
/// It does everything an [`ActorHandle`] does, which it dereferences to, and
/// adds [`supervise_with`](Self::supervise_with). Convert it with
/// [`into`](Into::into) where an `ActorHandle` is stored.
///
/// A handler that supervises children of its own uses
/// [`ManagedActor::supervise_deferred`](crate::actor::ManagedActor::supervise_deferred).
/// `ManagedActor::handle` hands it a plain `ActorHandle`, because waiting for
/// `supervise_with` there would never end.
///
/// Starting an actor that was made without a strategy returns an `ActorHandle`,
/// which has no `supervise_with`:
///
/// ```compile_fail,E0599
/// use acton_reactive::prelude::*;
///
/// #[acton_actor]
/// struct Pool;
///
/// async fn hire(app: &mut ActorRuntime, name: ActorConfig) {
///     let pool = app.new_actor::<Pool>().start().await;
///     let worker = |_: &mut ManagedActor<Idle, Pool>| {};
///     let hired = pool.supervise_with(app, name, worker).await;
/// }
/// ```
///
/// ```
/// use acton_reactive::prelude::*;
///
/// #[acton_actor]
/// struct Pool;
///
/// async fn hire(app: &mut ActorRuntime, name: ActorConfig) {
///     let pool = app
///         .new_supervisor::<Pool>(SupervisionStrategy::OneForOne)
///         .start()
///         .await;
///     let worker = |_: &mut ManagedActor<Idle, Pool>| {};
///     let hired = pool.supervise_with(app, name, worker).await;
/// }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SupervisorHandle(ActorHandle);

impl Deref for SupervisorHandle {
    type Target = ActorHandle;

    fn deref(&self) -> &ActorHandle {
        &self.0
    }
}

impl Borrow<ActorHandle> for SupervisorHandle {
    fn borrow(&self) -> &ActorHandle {
        &self.0
    }
}

impl From<SupervisorHandle> for ActorHandle {
    fn from(handle: SupervisorHandle) -> Self {
        handle.0
    }
}
