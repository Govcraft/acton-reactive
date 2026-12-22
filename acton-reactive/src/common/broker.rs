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

use std::any::TypeId;
use std::collections::HashSet;
use std::ops::{Deref, DerefMut};
use std::sync::Arc;

use acton_ern::Ern;
use dashmap::DashMap;
use futures_util::future::join_all;
use tracing::{error, instrument, trace};

use crate::actor::{ActorConfig, Idle, ManagedActor};
use crate::common::{
    ActorHandle, ActorRuntime, BrokerRef, Envelope, FutureBox, MessageError, Reply,
};
use crate::message::{
    BroadcastsFlushed, BrokerRequest, BrokerRequestEnvelope, FlushBroadcasts, MessageAddress,
    RemoveAllSubscriptions, RemoveSubscription, SubscribeBroker,
};
use crate::runtime::mpsc::error::TrySendError;
use crate::traits::{ActonMessage, ActorHandleInterface};

#[cfg(feature = "ipc")]
use crate::common::ipc::{IpcPushNotification, IpcTypeRegistry, SubscriptionManager};
#[cfg(feature = "ipc")]
use parking_lot::RwLock;

type SharedMessage = Arc<dyn ActonMessage + Send + Sync>;

/// A built-in broker can obtain the type directly from the shared payload.
/// This request fits in one mailbox slot without an outer allocation.
#[derive(Debug, Clone)]
pub(super) struct Publication(pub(super) SharedMessage);

/// Manages message subscriptions and broadcasts messages to interested subscribers.
///
/// The `Broker` acts as a central publish-subscribe hub within the Acton system.
/// Actors can subscribe to specific message types using the [`Subscribable`](crate::traits::Subscribable)
/// trait (typically via their [`ActorHandle`]). When a message is sent to the broker
/// through a handle or a [`BrokerRequest`], it identifies all actors subscribed
/// to that message's type and forwards the message to them concurrently.
///
/// Internally, the `Broker` runs as a specialized [`ManagedActor`]. Its subscription
/// list is maintained by three crate-internal request messages — add a subscription,
/// remove one subscription, and remove every subscription held by an actor — which the
/// [`Subscribable`](crate::traits::Subscribable) methods and the actor shutdown path
/// send on the caller's behalf.
/// Actors are removed from the subscription list explicitly via
/// [`Subscribable::unsubscribe`](crate::traits::Subscribable::unsubscribe) (or its
/// awaitable variant
/// [`Subscribable::unsubscribe_async`](crate::traits::Subscribable::unsubscribe_async))
/// or automatically when they stop. The automatic cleanup covers every termination
/// path, including panic terminations when the `catch-handler-panics` feature is
/// disabled.
///
/// It also dereferences ([`Deref`] and [`DerefMut`]) to its underlying [`ActorHandle`],
/// allowing direct use of handle methods where appropriate.
#[derive(Default, Debug, Clone)]
pub struct Broker {
    /// A thread-safe map storing subscribers keyed by message `TypeId`.
    /// The value is a set of tuples containing the subscriber's ID (`Ern`) and its `ActorHandle`.
    subscribers: Subscribers,
    /// Reuse the allocation, never the routes. Each publication takes a
    /// fresh snapshot and drains it before the next broker command.
    routes: Vec<MessageAddress>,
    /// The underlying handle for the broker actor itself.
    actor_handle: ActorHandle,
    /// Reference to IPC subscription manager for forwarding broadcasts to external clients.
    #[cfg(feature = "ipc")]
    ipc_subscription_manager: Arc<RwLock<Option<Arc<SubscriptionManager>>>>,
    /// Reference to IPC type registry for looking up type names.
    #[cfg(feature = "ipc")]
    ipc_type_registry: Arc<IpcTypeRegistry>,
}

/// Type alias for the internal storage of subscribers.
/// `TypeId` maps to a `HashSet` of `(Ern, ActorHandle)` tuples.
pub(super) type SubscriptionTable = DashMap<TypeId, HashSet<(Ern, ActorHandle)>>;
type Subscribers = Arc<SubscriptionTable>;

/// Allows immutable access to the underlying [`ActorHandle`] of the `Broker`.
///
/// This enables calling methods from [`ActorHandleInterface`] directly on an `Broker` instance.
impl Deref for Broker {
    type Target = ActorHandle;

    #[inline]
    fn deref(&self) -> &Self::Target {
        &self.actor_handle
    }
}

/// Allows mutable access to the underlying [`ActorHandle`] of the `Broker`.
///
/// This enables modifying the internal state of the broker's `ActorHandle`. Use with caution,
/// as direct mutable access might bypass intended broker logic if not used carefully.
impl DerefMut for Broker {
    #[inline]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.actor_handle
    }
}

impl Broker {
    /// Initializes the broker actor and starts its processing loop.
    ///
    /// This internal function creates the `ManagedActor` for the broker, configures
    /// its message handlers for `BrokerRequest` (triggering `broadcast`),
    /// `SubscribeBroker` (adding subscribers), `RemoveSubscription` (removing a
    /// single subscription), and `RemoveAllSubscriptions` (removing an actor from
    /// all subscriptions), and starts the actor.
    ///
    /// The subscription-bookkeeping handlers are registered with `mutate_on` so the
    /// broker processes them sequentially, in arrival order. This makes the ordering
    /// between subscribe, unsubscribe, and broadcast requests contractual rather than
    /// dependent on how concurrent read-only handlers happen to be drained.
    ///
    /// Returns the `ActorHandle` of the initialized broker actor.
    #[instrument]
    pub(crate) async fn initialize(runtime: ActorRuntime) -> BrokerRef {
        let actor_config = ActorConfig::new(Ern::with_root("broker_main").unwrap(), None);

        // Assert that the cancellation_token in the runtime is not cancelled before actor creation.
        assert!(
            !runtime.0.cancellation_token.is_cancelled(),
            "ActonInner cancellation_token must be present and active before creating ManagedActor in Broker::initialize"
        );

        // Create the ManagedActor for the broker. The model state *is* the Broker itself.
        let mut broker_actor: ManagedActor<Idle, Self> = ManagedActor::new(&runtime, &actor_config);

        // Set IPC-related fields on the broker model
        #[cfg(feature = "ipc")]
        {
            broker_actor.model.ipc_subscription_manager =
                runtime.0.ipc_subscription_manager.clone();
            broker_actor.model.ipc_type_registry = runtime.0.ipc_type_registry.clone();
        }

        // Configure the broker actor's message handlers.
        broker_actor
            .mutate_on::<Publication>(|actor, event| {
                let message = &event.message().0;
                actor.model.distribute(message.as_ref().type_id(), message)
            })
            .mutate_on::<BrokerRequest>(|actor, event| {
                let request = event.message();
                actor.model.distribute(request.message_type_id, &request.message)
            })
            .mutate_on::<SubscribeBroker>(|actor, event| {
                // Handler for subscription requests.
                let subscription_msg = event.message.clone();
                let type_id = subscription_msg.message_type_id;
                let subscriber_handle = subscription_msg.subscriber_context.clone();
                let subscriber_id = subscription_msg.subscriber_id;
                trace!(subscriber = %subscriber_id, message_type = ?type_id, "Broker received SubscribeBroker");

                let subscribers_map = actor.model.subscribers.clone(); // Clone Arc<DashMap>
                Box::pin(async move {
                    trace!(subscriber = %subscriber_id, message_type = ?type_id, "Subscription added");
                    Self::subscribe(&subscribers_map,type_id,(subscriber_id,subscriber_handle));
                })
            })
            .mutate_on::<RemoveSubscription>(|actor, event| {
                // Handler for single-subscription removal requests.
                let unsubscription_msg = event.message.clone();
                let type_id = unsubscription_msg.message_type_id;
                let subscriber_handle = unsubscription_msg.subscriber_context.clone();
                let subscriber_id = unsubscription_msg.subscriber_id;
                trace!(subscriber = %subscriber_id, message_type = ?type_id, "Broker received RemoveSubscription");

                let subscribers_map = actor.model.subscribers.clone(); // Clone Arc<DashMap>
                Box::pin(async move {
                    Self::remove_subscription(
                        &subscribers_map,
                        type_id,
                        &(subscriber_id.clone(), subscriber_handle),
                    );
                    trace!(subscriber = %subscriber_id, message_type = ?type_id, "Subscription removed");
                })
            })
            .mutate_on::<RemoveAllSubscriptions>(|actor, event| {
                // Handler for full removal requests, sent automatically when an actor stops.
                let subscriber=event.message.subscriber.clone();
                let subscriber_id = subscriber.id();
                trace!(subscriber = %subscriber_id, "Broker received RemoveAllSubscriptions");

                let subscribers_map = actor.model.subscribers.clone(); // Clone Arc<DashMap>
                Box::pin(async move {
                    Self::remove_all_subscriptions(&subscribers_map, &subscriber);
                    trace!(subscriber = %subscriber_id, "All subscriptions removed");
                })
            })
            .mutate_on::<FlushBroadcasts>(|_actor, event| {
                // The barrier. This handler does no work of its own; reaching it is the
                // whole point. Because this is a mutable handler on a FIFO inbox, every
                // `BrokerRequest` queued ahead of it has already been fanned out to every
                // subscriber's inbox by the time we get here, so the reply carries that
                // guarantee to the caller.
                trace!("Broker received FlushBroadcasts");
                let reply = event.reply_envelope();
                Box::pin(async move {
                    reply.send(BroadcastsFlushed).await;
                })
            });

        trace!("Starting the Broker actor...");
        let mut broker_handle = broker_actor.start().await;
        // The broker needs a reference to itself to function correctly via its handle.
        broker_handle.set_broker(broker_handle.clone());
        trace!("Broker started with handle ID: {}", broker_handle.id());
        broker_handle
    }

    /// Admit ordinary and compact requests in the same FIFO. IPC forwarding
    /// follows local delivery, even when some subscribers need more time.
    fn distribute(&mut self, type_id: TypeId, message: &SharedMessage) -> FutureBox {
        let waiting = Self::fan_out(&self.subscribers, &mut self.routes, type_id, message);
        if waiting.is_empty() {
            #[cfg(feature = "ipc")]
            Self::forward_to_ipc(
                &self.ipc_subscription_manager,
                &self.ipc_type_registry,
                type_id,
                message,
            );
            return Reply::ready();
        }

        #[cfg(feature = "ipc")]
        let ipc = (
            self.ipc_subscription_manager.clone(),
            self.ipc_type_registry.clone(),
            message.clone(),
        );
        Reply::pending(async move {
            Self::deliver_waiting(waiting).await;
            #[cfg(feature = "ipc")]
            Self::forward_to_ipc(&ipc.0, &ipc.1, type_id, &ipc.2);
        })
    }

    /// Broadcast a shared message to the current subscribers. Completion
    /// covers admission to every open inbox, even if some were initially full.
    pub async fn broadcast(subscribers: Subscribers, request: BrokerRequest) {
        let waiting = Self::fan_out(
            &subscribers,
            &mut Vec::new(),
            request.message_type_id,
            &request.message,
        );
        if !waiting.is_empty() {
            Self::deliver_waiting(waiting).await;
        }
    }

    /// Snapshot under the shard lock. Release it before waking a reader, as
    /// a subscriber might need this very shard to retire and close its inbox.
    fn fan_out(
        subscribers: &Subscribers,
        routes: &mut Vec<MessageAddress>,
        type_id: TypeId,
        message: &SharedMessage,
    ) -> Vec<(MessageAddress, Envelope)> {
        let mut waiting = Vec::new();
        let Some(entries) = subscribers.get(&type_id) else {
            return waiting;
        };
        routes.extend(entries.iter().map(|(_, actor)| actor.reply_address()));
        drop(entries);
        trace!(count = routes.len(), message_type = ?type_id, "Broadcasting message");

        // The driver unwraps a BrokerRequestEnvelope once. Only a user
        // broadcasting that wrapper itself needs an extra layer.
        let wrapped: SharedMessage;
        let payload = if message.as_ref().as_any().is::<BrokerRequestEnvelope>() {
            wrapped = Arc::new(BrokerRequestEnvelope {
                message: message.clone(),
            });
            &wrapped
        } else {
            message
        };
        for route in routes.drain(..) {
            let envelope = Envelope::direct(crate::message::Payload::Shared(Arc::clone(payload)));
            match route.channel().try_send(envelope) {
                Ok(()) => {}
                Err(TrySendError::Full(pending)) => waiting.push((route, pending)),
                Err(TrySendError::Closed(_)) => Self::log_closed(&route),
            }
        }
        waiting
    }

    /// A full subscriber must not block delivery to other full subscribers
    /// that become ready first. The broker awaits the entire batch before it
    /// processes a flush, a subscription change or another publication.
    async fn deliver_waiting(waiting: Vec<(MessageAddress, Envelope)>) {
        join_all(waiting.into_iter().map(|(route, pending)| async move {
            if route.channel().send(pending).await.is_err() {
                Self::log_closed(&route);
            }
        }))
        .await;
    }

    fn log_closed(route: &MessageAddress) {
        error!(sender = %route.id(), error = %MessageError::ChannelClosed, "Message delivery failed");
    }

    fn subscribe(subscribers: &Subscribers, type_id: TypeId, subscriber: (Ern, ActorHandle)) {
        let mut entry = subscribers.entry(type_id).or_default();
        if subscriber
            .1
            .root()
            .is_none_or(|slot| slot.subscribe(subscribers))
        {
            entry.replace(subscriber);
        } else {
            // A delayed subscription cannot resurrect a retired root.
            drop(entry);
            subscribers.remove_if(&type_id, |_, set| set.is_empty());
        }
    }

    /// Removes a single subscription entry from the subscriber map.
    ///
    /// Looks up the subscriber set for `type_id` and removes the matching
    /// `(Ern, ActorHandle)` entry. If the set becomes empty as a result, the
    /// map entry for `type_id` is removed entirely so the map does not
    /// accumulate empty sets over time.
    ///
    /// # Arguments
    ///
    /// * `subscribers`: The subscriber map to remove the entry from.
    /// * `type_id`: The `TypeId` of the message type being unsubscribed.
    /// * `subscriber`: The `(Ern, ActorHandle)` entry identifying the subscriber.
    fn remove_subscription(
        subscribers: &Subscribers,
        type_id: TypeId,
        subscriber: &(Ern, ActorHandle),
    ) {
        if let Some(mut entry) = subscribers.get_mut(&type_id) {
            if entry
                .get(subscriber)
                .is_some_and(|(_, active)| active.outbox().same_channel(subscriber.1.outbox()))
            {
                entry.value_mut().remove(subscriber);
            }
        }
        // Drop the now-empty set (the guard above is released before this call).
        subscribers.remove_if(&type_id, |_, set| set.is_empty());
    }

    /// Removes an actor from every subscriber set in the map.
    ///
    /// Used during actor shutdown to ensure a stopped actor's handle no longer
    /// receives broadcasts. Any subscriber sets left empty by the removal are
    /// dropped from the map entirely.
    ///
    /// # Arguments
    ///
    /// * `subscribers`: The subscriber map to remove the actor from.
    /// * `subscriber`: The precise actor incarnation to remove.
    fn remove_all_subscriptions(subscribers: &Subscribers, subscriber: &ActorHandle) {
        subscribers.retain(|_, set| {
            set.retain(|(_, handle)| !handle.outbox().same_channel(subscriber.outbox()));
            !set.is_empty()
        });
    }

    /// Forwards a broadcast message to IPC clients subscribed to this message type.
    ///
    /// This method checks if there's an active IPC subscription manager and, if so,
    /// looks up the message type name from the IPC type registry and forwards the
    /// message to all subscribed external clients.
    ///
    /// Only available when the `ipc` feature is enabled.
    #[cfg(feature = "ipc")]
    fn forward_to_ipc(
        ipc_sub_mgr: &Arc<RwLock<Option<Arc<SubscriptionManager>>>>,
        ipc_type_reg: &Arc<IpcTypeRegistry>,
        type_id: TypeId,
        message: &SharedMessage,
    ) {
        // Check if there's an active subscription manager
        let sub_mgr = {
            let guard = ipc_sub_mgr.read();
            guard.clone()
        };

        let Some(sub_mgr) = sub_mgr else {
            trace!("No IPC subscription manager active, skipping IPC forward");
            return;
        };

        // Look up the type name in the IPC registry
        let Some(type_name) = ipc_type_reg.get_type_name_by_id(&type_id) else {
            trace!(?type_id, "Type not registered for IPC, skipping forward");
            return;
        };

        // Serialize the message payload to JSON for IPC transmission
        let payload_json = match ipc_type_reg.serialize_by_type_id(&type_id, message.as_ref()) {
            Ok(json) => json,
            Err(e) => {
                trace!(type_name, error = %e, "Failed to serialize payload for IPC forward");
                return;
            }
        };

        // Create and forward the push notification
        let notification = IpcPushNotification::new(type_name.clone(), None, payload_json);
        sub_mgr.forward_to_subscribers(&notification);
        trace!(type_name, "Forwarded broadcast to IPC subscribers");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates an `ActorHandle` with the given identifier for use as a test subscriber.
    fn handle_with_id(id: &Ern) -> ActorHandle {
        let (outbox, _inbox) = crate::runtime::mpsc::channel(8);
        ActorHandle::new(id.clone(), outbox)
    }

    /// Creates a fresh, unique `Ern` with the given root name.
    fn new_id(root: &str) -> Ern {
        Ern::with_root(root).expect("valid ERN root")
    }

    /// Inserts a subscriber entry for the given type into the map.
    fn insert_subscriber(subscribers: &Subscribers, type_id: TypeId, id: &Ern) -> ActorHandle {
        let handle = handle_with_id(id);
        Broker::subscribe(subscribers, type_id, (id.clone(), handle.clone()));
        handle
    }

    #[test]
    fn a_custom_broker_still_receives_public_requests_with_type_names() {
        use crate::traits::Broadcaster;
        let runtime = crate::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (tx, mut rx) = crate::runtime::mpsc::channel(1);
        let mut custom = ActorHandle::new(new_id("broker_main"), tx);
        // Even identical identifiers do not make these the same mailbox.
        custom.set_broker(handle_with_id(&custom.id()));
        let mut publisher = handle_with_id(&new_id("publisher"));
        publisher.set_broker(custom);
        runtime.block_on(publisher.broadcast(42_u16));
        let mail = rx.try_recv().unwrap();
        let request = mail.message.into_value::<BrokerRequest>().unwrap();
        assert_eq!(request.message_type_name, std::any::type_name::<u16>());
        assert_eq!(request.message_type_id, TypeId::of::<u16>());
        assert_eq!(
            request.message.as_ref().as_any().downcast_ref::<u16>(),
            Some(&42)
        );
    }

    #[acton_test::prelude::acton_test(flavor = "current_thread")]
    async fn handle_and_explicit_broadcasts_share_the_same_order_and_barrier() {
        use crate::traits::{Broadcaster, Request, Subscribable};

        #[derive(Clone, Debug)]
        struct Contents;
        impl Request for Contents {
            type Response = Vec<u32>;
        }

        let mut app = crate::common::ActonApp::launch_async().await;
        let mut listener = app.new_actor::<Vec<u32>>();
        listener.mutate_on_sync::<u32>(|actor, event| actor.model.push(*event.message()));
        listener.mutate_on::<Contents>(|actor, event| {
            let reply = event.reply_envelope();
            let messages = std::mem::take(&mut actor.model);
            Reply::pending(async move { reply.send(messages).await })
        });
        let listener = listener.start().await;
        listener.subscribe::<u32>().await;
        let broker = app.broker();
        listener.broadcast(1_u32).await;
        broker.send(BrokerRequest::new(2_u32)).await;
        broker.broadcast(3_u32).await;
        broker.ask(FlushBroadcasts).await.unwrap();
        assert_eq!(listener.ask(Contents).await.unwrap(), [1, 2, 3]);
        app.shutdown_all().await.unwrap();
    }

    #[test]
    fn dropping_an_idle_builder_clears_even_late_subscriptions() {
        let mut runtime = ActorRuntime::default();
        let subscribers: Subscribers = Arc::default();
        let builder = runtime.new_actor::<()>();
        let handle = builder.handle().clone();
        let key = TypeId::of::<u32>();
        Broker::subscribe(&subscribers, key, (handle.id(), handle.clone()));
        assert_eq!(subscribers.len(), 1);
        drop(builder);
        assert!(subscribers.is_empty());
        Broker::subscribe(&subscribers, key, (handle.id(), handle));
        assert!(subscribers.is_empty());
    }

    #[test]
    fn stopping_a_root_removes_its_subscriptions_before_the_join_returns() {
        let rt = crate::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let mut app = crate::common::ActonApp::launch_async().await;
            let subscribers: Subscribers = Arc::default();
            let actor = app.new_actor::<()>().start().await;
            let key = TypeId::of::<u32>();
            Broker::subscribe(&subscribers, key, (actor.id(), actor.clone()));
            assert_eq!(subscribers.len(), 1);
            actor.stop().await.unwrap();
            assert!(subscribers.is_empty());
            assert_eq!(app.actor_count(), 0);
            Broker::subscribe(&subscribers, key, (actor.id(), actor));
            assert!(subscribers.is_empty());
            app.shutdown_all().await.unwrap();
        });
    }

    #[test]
    fn a_full_subscriber_allows_other_deliveries_and_subscription_updates() {
        use std::future::Future;
        use std::pin::pin;
        use std::task::{Context, Waker};

        let rt = crate::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let subscribers: Subscribers = Arc::default();
        let key = TypeId::of::<u32>();
        let (slow_tx, slow_rx) = crate::runtime::mpsc::channel(1);
        let (fast_tx, mut fast_rx) = crate::runtime::mpsc::channel(1);
        let slow = ActorHandle::new(new_id("blocked"), slow_tx);
        let fast = ActorHandle::new(new_id("ready"), fast_tx);
        rt.block_on(slow.send(0_u32));
        for actor in [&slow, &fast] {
            Broker::subscribe(&subscribers, key, (actor.id(), actor.clone()));
        }
        let mut batch = pin!(Broker::broadcast(
            subscribers.clone(),
            BrokerRequest::new(1_u32)
        ));
        assert!(batch
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        let delivered = fast_rx.try_recv().unwrap();
        assert_eq!(
            delivered.message.as_ref().as_any().downcast_ref::<u32>(),
            Some(&1)
        );
        assert!(delivered.reply_to.is_none());
        assert!(subscribers.try_get_mut(&key).is_present());
        drop(slow_rx);
        rt.block_on(batch);
        assert!(fast_rx.is_empty());
    }

    #[test]
    fn two_full_subscribers_can_resume_in_reverse_order() {
        use std::future::Future;
        use std::pin::pin;
        use std::task::{Context, Waker};

        let rt = crate::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let subscribers: Subscribers = Arc::default();
        let (a_tx, a_rx) = crate::runtime::mpsc::channel(1);
        let (b_tx, b_rx) = crate::runtime::mpsc::channel(1);
        let a = ActorHandle::new(new_id("a"), a_tx);
        let b = ActorHandle::new(new_id("b"), b_tx);
        for actor in [&a, &b] {
            rt.block_on(actor.send(0_u32));
            Broker::subscribe(
                &subscribers,
                TypeId::of::<u32>(),
                (actor.id(), actor.clone()),
            );
        }
        let mut routes = Vec::new();
        let request = BrokerRequest::new(1_u32);
        let waiting = Broker::fan_out(
            &subscribers,
            &mut routes,
            request.message_type_id,
            &request.message,
        );
        assert!(routes.is_empty());
        assert_eq!(waiting.len(), 2);
        let (first, mut second) = if waiting[0].0 == a.reply_address() {
            (a_rx, b_rx)
        } else {
            (b_rx, a_rx)
        };
        let mut batch = pin!(Broker::deliver_waiting(waiting));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(batch.as_mut().poll(&mut cx).is_pending());
        drop(second.try_recv().unwrap());
        assert!(batch.as_mut().poll(&mut cx).is_pending());
        let delivered = second.try_recv().unwrap();
        assert_eq!(
            delivered.message.as_ref().as_any().downcast_ref::<u32>(),
            Some(&1)
        );
        drop(first);
        rt.block_on(batch);
        assert!(second.is_empty());
    }

    #[test]
    fn broadcasting_a_wrapper_preserves_the_user_payload_after_one_unwrap() {
        let subscribers: Subscribers = Arc::default();
        let (tx, mut rx) = crate::runtime::mpsc::channel(1);
        let actor = ActorHandle::new(new_id("wrapper"), tx);
        let request = BrokerRequest::new(BrokerRequestEnvelope::new(3_u32));
        Broker::subscribe(&subscribers, request.message_type_id, (actor.id(), actor));
        let waiting = Broker::fan_out(
            &subscribers,
            &mut Vec::new(),
            request.message_type_id,
            &request.message,
        );
        assert!(waiting.is_empty());
        let delivery = rx.try_recv().unwrap();
        let wrapped = delivery
            .message
            .as_ref()
            .as_any()
            .downcast_ref::<BrokerRequestEnvelope>()
            .unwrap();
        assert!(Arc::ptr_eq(&wrapped.message, &request.message));
    }

    #[test]
    fn old_incarnation_cannot_remove_a_replacement_subscription() {
        let subscribers: Subscribers = Arc::default();
        let key = TypeId::of::<u32>();
        let id = new_id("shared");
        let old = insert_subscriber(&subscribers, key, &id);
        let current = insert_subscriber(&subscribers, key, &id);
        Broker::remove_all_subscriptions(&subscribers, &old);
        Broker::remove_subscription(&subscribers, key, &(id.clone(), old));
        assert_eq!(subscribers.len(), 1);
        Broker::remove_subscription(&subscribers, key, &(id, current));
        assert!(subscribers.is_empty());
    }

    #[test]
    fn remove_subscription_removes_only_the_matching_entry() {
        let subscribers: Subscribers = Arc::default();
        let type_id = TypeId::of::<u32>();
        let first_id = new_id("first");
        let second_id = new_id("second");
        let first = insert_subscriber(&subscribers, type_id, &first_id);
        insert_subscriber(&subscribers, type_id, &second_id);

        Broker::remove_subscription(&subscribers, type_id, &(first_id, first));

        let remaining = subscribers.get(&type_id).expect("set should remain");
        assert_eq!(remaining.len(), 1);
        assert!(remaining.iter().all(|(id, _)| id == &second_id));
        drop(remaining);
    }

    #[test]
    fn remove_subscription_drops_empty_sets() {
        let subscribers: Subscribers = Arc::default();
        let type_id = TypeId::of::<u32>();
        let subscriber_id = new_id("solo");
        let handle = insert_subscriber(&subscribers, type_id, &subscriber_id);

        Broker::remove_subscription(&subscribers, type_id, &(subscriber_id, handle));

        assert!(
            !subscribers.contains_key(&type_id),
            "empty subscriber sets should be removed from the map"
        );
    }

    #[test]
    fn remove_all_subscriptions_removes_actor_from_every_type() {
        let subscribers: Subscribers = Arc::default();
        let first_type = TypeId::of::<u32>();
        let second_type = TypeId::of::<String>();
        let stopping_id = new_id("stopping");
        let surviving_id = new_id("surviving");
        let stopping = insert_subscriber(&subscribers, first_type, &stopping_id);
        Broker::subscribe(&subscribers, second_type, (stopping_id, stopping.clone()));
        insert_subscriber(&subscribers, second_type, &surviving_id);

        Broker::remove_all_subscriptions(&subscribers, &stopping);

        assert!(
            !subscribers.contains_key(&first_type),
            "sets left empty by the removal should be dropped"
        );
        let remaining = subscribers.get(&second_type).expect("set should remain");
        assert_eq!(remaining.len(), 1);
        assert!(remaining.iter().all(|(id, _)| id == &surviving_id));
        drop(remaining);
    }
}
