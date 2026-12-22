/*
 * Copyright (c) 2026. Govcraft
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

//! What an actor does, apart from what it knows.
//!
//! An actor owns its model alone, but thousands of actors of one kind can
//! follow the same handlers. [`Handlers`] is that table, and [`Behavior`] is
//! the public way to declare one and let many actors share it.

use std::any::TypeId;
use std::collections::HashMap;
use std::fmt::{self, Debug, Formatter};
use std::iter::successors;
use std::sync::Arc;

use super::{Idle, ManagedActor};
use crate::actor::{ActorRole, Plain};
use crate::common::{AsyncLifecycleHandler, ErrorHandler, LifecycleHandler, ReactorItem};

mod reactors;
use reactors::Reactors;

/// The message type that failed and the error type it failed with.
type ErrorKey = (TypeId, TypeId);

/// Allocate hooks and recovery rules only for layers that register them.
pub(super) struct Extensions<Model: Default + Send + Debug + 'static, R: ActorRole> {
    errors: HashMap<ErrorKey, Box<ErrorHandler<Model, R>>>,
    pub(super) before_start: AsyncLifecycleHandler<Model, R>,
    pub(super) after_start: AsyncLifecycleHandler<Model, R>,
    pub(super) before_stop: AsyncLifecycleHandler<Model, R>,
    pub(super) after_stop: AsyncLifecycleHandler<Model, R>,
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Default for Extensions<Model, R> {
    fn default() -> Self {
        Self {
            errors: HashMap::new(),
            before_start: None,
            after_start: None,
            before_stop: None,
            after_stop: None,
        }
    }
}

/// The handlers and hooks an actor follows, in layers.
///
/// An actor's own registrations form the top layer. A table that others may be
/// following is never edited: the next registration starts a new layer over it.
pub struct Handlers<Model: Default + Send + Debug + 'static, R: ActorRole> {
    reactors: Reactors<ReactorItem<Model, R>>,
    extensions: Option<Box<Extensions<Model, R>>>,
    /// Where to look for what this layer does not say.
    base: Option<Arc<Self>>,
    /// Set once this table belongs to a [`Behavior`].
    sealed: bool,
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Default for Handlers<Model, R> {
    fn default() -> Self {
        Self {
            reactors: Reactors::default(),
            extensions: None,
            base: None,
            sealed: false,
        }
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Handlers<Model, R> {
    /// This layer, then each one under it.
    fn layers(&self) -> impl Iterator<Item = &Self> {
        successors(Some(self), |layer| layer.base.as_deref())
    }

    fn extensions(&self) -> impl Iterator<Item = &Extensions<Model, R>> {
        self.layers()
            .filter_map(|layer| layer.extensions.as_deref())
    }

    pub(super) fn extensions_mut(&mut self) -> &mut Extensions<Model, R> {
        self.extensions.get_or_insert_default()
    }

    /// Registers a message handler. A mutable handler wins over a read-only
    /// one for the same message, whichever was registered first.
    pub(super) fn react(&mut self, message: TypeId, reactor: ReactorItem<Model, R>) {
        let writes = self
            .reactors
            .get(message)
            .is_some_and(ReactorItem::is_mutable);
        if reactor.is_mutable() || !writes {
            self.reactors.insert(message, reactor);
        }
    }

    pub(super) fn recover(&mut self, key: ErrorKey, handler: Box<ErrorHandler<Model, R>>) {
        self.extensions_mut().errors.insert(key, handler);
    }

    pub(super) fn reactor(&self, message: TypeId) -> Option<&ReactorItem<Model, R>> {
        self.layers().find_map(|layer| layer.reactors.get(message))
    }

    /// No read deadline is needed unless a handler can queue asynchronous
    /// work. An overridden base handler can only cause an extra clock read.
    pub(super) fn may_queue_reads(&self) -> bool {
        self.layers().any(|layer| {
            layer.reactors.any(|reactor| {
                matches!(
                    reactor,
                    ReactorItem::ReadOnly(_) | ReactorItem::ReadOnlyFallible(_)
                )
            })
        })
    }

    pub(super) fn recovery(&self, key: ErrorKey) -> Option<&ErrorHandler<Model, R>> {
        self.extensions()
            .find_map(|layer| layer.errors.get(&key).map(AsRef::as_ref))
    }

    pub(super) fn before_start(&self) -> Option<&LifecycleHandler<Model, R>> {
        self.extensions()
            .find_map(|layer| layer.before_start.as_deref())
    }

    pub(super) fn after_start(&self) -> Option<&LifecycleHandler<Model, R>> {
        self.extensions()
            .find_map(|layer| layer.after_start.as_deref())
    }

    pub(super) fn before_stop(&self) -> Option<&LifecycleHandler<Model, R>> {
        self.extensions()
            .find_map(|layer| layer.before_stop.as_deref())
    }

    pub(super) fn after_stop(&self) -> Option<&LifecycleHandler<Model, R>> {
        self.extensions()
            .find_map(|layer| layer.after_stop.as_deref())
    }

    fn is_empty(&self) -> bool {
        self.base.is_none() && self.reactors.len() == 0 && self.extensions.is_none()
    }
}

/// Handlers and lifecycle hooks declared once and followed by many actors.
///
/// Registering handlers on an actor builds a table for that actor alone. That
/// is the right default, and it costs about a kilobyte an actor once there are
/// a dozen handlers. When thousands of actors do the same things with
/// different models, declare the handlers here and let each actor
/// [`follow`](ManagedActor::follow) them. Each actor then pays for one pointer
/// and starts without registering anything.
///
/// ```
/// use acton_reactive::prelude::*;
///
/// #[acton_actor]
/// struct Counter { count: u64 }
///
/// #[acton_message]
/// struct Increment;
///
/// # async fn example(app: &mut ActorRuntime) {
/// let counting = Behavior::<Counter>::new(|actor| {
///     actor.mutate_on::<Increment>(|actor, _| {
///         actor.model.count += 1;
///         Reply::ready()
///     });
/// });
///
/// for _ in 0..10_000 {
///     let mut counter = app.new_actor::<Counter>();
///     counter.follow(&counting);
///     counter.start().await;
/// }
/// # }
/// ```
///
/// # What belongs to one actor stays in its model
///
/// A handler is shared by every actor that follows the behavior, so it must
/// reach anything particular to one of them through `actor.model` or
/// `actor.handle()`, never through a captured value.
pub struct Behavior<Model: Default + Send + Debug + 'static, R: ActorRole = Plain>(
    Arc<Handlers<Model, R>>,
);

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Behavior<Model, R> {
    /// Declares a behavior with the methods that configure an actor.
    ///
    /// `declare` runs once, now, on a stand-in that never starts. Its handlers
    /// and lifecycle hooks are kept and everything else about it is discarded,
    /// so its model, its handle and its settings mean nothing outside the call.
    pub fn new(declare: impl FnOnce(&mut ManagedActor<Idle, Model, R>)) -> Self {
        let mut actor = ManagedActor::<Idle, Model, R>::for_declaring_handlers();
        declare(&mut actor);
        actor.edit_handlers(|own| own.sealed = true);
        Self(actor.handlers)
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Clone for Behavior<Model, R> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> Debug for Behavior<Model, R> {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        let messages: usize = self.0.layers().map(|layer| layer.reactors.len()).sum();
        f.debug_struct("Behavior")
            .field("model", &std::any::type_name::<Model>())
            .field("messages", &messages)
            .finish_non_exhaustive()
    }
}

impl<Model: Default + Send + Debug + 'static, R: ActorRole> ManagedActor<Idle, Model, R> {
    /// Follows `behavior` for every message, error and hook that this actor
    /// has no registration of its own for.
    ///
    /// Handlers registered on the actor itself win, before or after this call.
    /// An actor follows one behavior, so a second call replaces the first.
    pub fn follow(&mut self, behavior: &Behavior<Model, R>) -> &mut Self {
        let shared = Arc::clone(&behavior.0);
        if self.handlers.sealed || self.handlers.is_empty() {
            self.handlers = shared;
        } else {
            self.edit_handlers(|own| own.base = Some(shared));
        }
        self
    }

    /// Changes this actor's own layer, starting one if it has none yet.
    pub(super) fn edit_handlers(
        &mut self,
        edit: impl FnOnce(&mut Handlers<Model, R>),
    ) -> &mut Self {
        if let Some(own) = Arc::get_mut(&mut self.handlers).filter(|own| !own.sealed) {
            edit(own);
            return self;
        }
        let mut own = Handlers {
            base: Some(Arc::clone(&self.handlers)),
            ..Handlers::default()
        };
        edit(&mut own);
        self.handlers = Arc::new(own);
        self
    }
}
