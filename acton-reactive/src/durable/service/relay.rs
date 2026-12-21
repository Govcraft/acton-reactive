//! One independent head-of-line per destination. The replica driver never
//! waits on a remote quorum from within a protocol step.

use std::{io, sync::Arc, time::Duration};

use futures_util::{stream::FuturesUnordered, FutureExt, StreamExt};
use serde_json::Value;

use super::{propose, Submission};
use crate::{
    distributed::{AgentUri, DeliveryError, Node, RemoteActor},
    durable::{
        group::Group,
        model::Intent,
        outbox::{Delivery, Queue},
        shared::invalid,
        DurableRequest,
    },
    prelude::Clock,
    runtime::{mpsc, sync::watch},
};

type Head = Option<DurableRequest<Value>>;

pub(super) struct Publisher(Vec<watch::Sender<Head>>);

impl Publisher {
    pub fn update(&self, primary: bool, queues: &[Queue]) {
        for (publisher, queue) in self.0.iter().zip(queues) {
            let current = if primary { queue.head() } else { None };
            if publisher.borrow().as_ref() != current {
                publisher.send_replace(current.cloned());
            }
        }
    }
}

pub(super) struct Relay {
    clock: Arc<dyn Clock>,
    destination: usize,
    source: [u8; 32],
    target: [u8; 32],
    routes: Vec<RemoteActor>,
    heads: watch::Receiver<Head>,
    proposals: mpsc::Sender<Submission>,
}

pub(super) fn prepare(
    node: &Node,
    group: &Group,
    tx: &mpsc::Sender<Submission>,
) -> io::Result<(Publisher, Vec<Relay>)> {
    let mut publishers = Vec::new();
    let mut relays = Vec::new();
    for (destination, route) in group.routes.outgoing.values().enumerate() {
        let address = AgentUri::parse(&route.address).map_err(invalid)?;
        let (publish, heads) = watch::channel(None);
        publishers.push(publish);
        relays.push(Relay {
            clock: node.clock(),
            destination,
            source: group.target,
            target: route.binding,
            routes: route
                .members
                .iter()
                .map(|&peer| node.actor_at(peer, &address))
                .collect(),
            heads,
            proposals: tx.clone(),
        });
    }
    Ok((Publisher(publishers), relays))
}

impl Relay {
    pub async fn run(mut self) {
        let mut pause = Duration::from_millis(10);
        loop {
            let current = self.heads.borrow_and_update().clone();
            if let Some(request) = current {
                let attempt = Self::deliver(
                    &self.routes,
                    &self.proposals,
                    self.destination,
                    Delivery {
                        source: self.source,
                        destination: self.target,
                        request,
                    },
                );
                // Losing the primary role or replacing the queue head cancels
                // the old attempt. Already committed work is deduplicated.
                let result = futures_util::select_biased! {
                    update=self.heads.changed().fuse()=> {
                        if update.is_err(){return;}
                        pause=Duration::from_millis(10);
                        continue;
                    },
                    result=attempt.fuse()=>result,
                };
                if let Err(error) = result {
                    tracing::debug!(destination=self.destination,%error,"durable delivery pending");
                    let timer = self.clock.timer(self.clock.now() + pause);
                    pause = (pause * 2).min(Duration::from_secs(1));
                    futures_util::select_biased! {
                        update=self.heads.changed().fuse()=>if update.is_err(){return;},
                        ()=timer.fuse()=>continue,
                    }
                    continue;
                }
            }
            pause = Duration::from_millis(10);
            if self.heads.changed().await.is_err() {
                return;
            }
        }
    }

    async fn deliver(
        routes: &[RemoteActor],
        tx: &mpsc::Sender<Submission>,
        destination: usize,
        packet: Delivery,
    ) -> Result<(), DeliveryError> {
        let mut attempts = FuturesUnordered::new();
        for route in routes {
            if route.peer().is_ok() {
                attempts.push(route.ask_with_timeout(packet.clone(), Duration::from_secs(2)));
            }
        }
        let mut failure = DeliveryError::NoRoute;
        while let Some(result) = attempts.next().await {
            match result {
                Ok(()) => {
                    let intent = Intent::Confirm {
                        destination,
                        sequence: packet.request.sequence,
                    };
                    return propose(tx, intent).await.map(drop);
                }
                Err(error) => failure = error,
            }
        }
        Err(failure)
    }
}
