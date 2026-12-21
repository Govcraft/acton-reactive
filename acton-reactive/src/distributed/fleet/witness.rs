//! Validate a worker's assignment and each admission directly with voters.
//! An elapsed deadline can withdraw a route, never establish ownership.
use super::{
    super::{within, Registration},
    contract::Plan,
    protocol::{wire, Owner},
    state::Directory,
    DeliveryError, Export, Node, PeerId, POLL, RPC,
};
use crate::{
    durable::{ReplicaHandle, ReplicaRole},
    prelude::{RemoteRequest, Request},
};
use futures_util::{stream::FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Check {
    Live {
        view: u64,
    },
    Own {
        owner: Owner,
    },
    Activate {
        owner: Owner,
        image: [u8; 32],
    },
    Dispatch {
        owner: Owner,
        serial: u64,
        hash: [u8; 32],
    },
}
wire!(Check, bool, "check");

impl Check {
    fn verify(
        &self,
        peer: PeerId,
        replica: &ReplicaHandle<Directory>,
    ) -> Result<bool, DeliveryError> {
        let owner = match self {
            Self::Live { view } => {
                let status = replica.status();
                return Ok(status.view == *view
                    && status.primary == Some(peer)
                    && matches!(status.role, ReplicaRole::Primary | ReplicaRole::Backup));
            }
            Self::Own { owner } | Self::Activate { owner, .. } | Self::Dispatch { owner, .. } => {
                owner
            }
        };
        if owner.worker != peer {
            return Err(DeliveryError::Denied);
        }
        let point = replica.checkpoint()?;
        if point.status.view != owner.view
            || point.status.primary != Some(owner.primary)
            || !matches!(
                point.status.role,
                ReplicaRole::Primary | ReplicaRole::Backup
            )
            || point.state.owner.as_ref() != Some(owner)
        {
            return Ok(false);
        }
        Ok(match self {
            Self::Activate { image, .. } => {
                point.status.committed == owner.epoch && point.state.image.hash()? == *image
            }
            Self::Dispatch { serial, hash, .. } => {
                point.status.committed == *serial && point.state.pending == Some(*hash)
            }
            Self::Live { .. } => false,
            Self::Own { .. } => true,
        })
    }

    pub async fn majority(&self, node: &Node, plan: &Plan) -> bool {
        let mut replies = FuturesUnordered::new();
        for &voter in &plan.contract.voters {
            let remote = node.actor_at(voter, &plan.witness);
            let check = self.clone();
            replies.push(async move { remote.ask_with_timeout(check, POLL).await });
        }
        let needed = replies.len() / 2 + 1;
        let mut yes = 0;
        while let Some(result) = replies.next().await {
            if result == Ok(true) {
                yes += 1;
            }
            if yes >= needed {
                return true;
            }
            if yes + replies.len() < needed {
                return false;
            }
        }
        false
    }

    pub async fn connected(node: &Node, plan: &Plan, view: u64) -> bool {
        Self::Live { view }.majority(node, plan).await
    }

    pub async fn confirm(&self, node: &Node, plan: &Plan) -> Result<(), DeliveryError> {
        // A backup can still be waiting for the heartbeat carrying a commit.
        let clock = node.clock();
        within(clock.as_ref(), RPC / 2, async {
            loop {
                if self.majority(node, plan).await {
                    return Ok(());
                }
                clock.timer(clock.now() + Duration::from_millis(20)).await;
            }
        })
        .await
    }
}

pub(super) fn publish(
    registration: &mut Registration,
    plan: &Plan,
    replica: ReplicaHandle<Directory>,
) -> Result<(), DeliveryError> {
    let mut export = Export::gateway(&plan.witness);
    for &peer in plan.contract.workers.iter().chain(&plan.contract.voters) {
        export = export.allow(peer);
    }
    registration.publish(export.forward::<Check, _, _>(move |peer, request| {
        std::future::ready(request.verify(peer, &replica))
    })?)
}
