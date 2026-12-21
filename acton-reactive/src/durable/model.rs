//! Deterministic application state, command admission and replay.

use acton_consensus::StateRoot;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{DurableActor, DurableRequest};
use crate::distributed::DeliveryError;

// Even with JSON's expansion of a byte array, a complete snapshot and
// eight retained operations fit in one 256 KiB transport frame.
pub(super) const MAX_SNAPSHOT: usize = 32 * 1024;
pub(super) const MAX_CHANGE: usize = 8 * 1024;
pub(super) const SNAPSHOT_INTERVAL: u64 = 8;

pub(super) fn digest(bytes: &[u8]) -> StateRoot {
    Sha256::digest(bytes).into()
}

pub(super) fn bytes<T: Serialize>(item: &T) -> Result<Vec<u8>, DeliveryError> {
    serde_json::to_vec(item).map_err(|_| DeliveryError::InvalidMessage)
}

fn value<T: Serialize>(item: &T) -> Result<Value, DeliveryError> {
    let mut item = serde_json::to_value(item).map_err(|_| DeliveryError::InvalidMessage)?;
    item.sort_all_objects();
    Ok(item)
}

fn decode<T: DeserializeOwned>(item: &Value) -> Result<T, DeliveryError> {
    serde_json::from_value(item.clone()).map_err(|_| DeliveryError::InvalidMessage)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Intent {
    // Index into the immutable, sorted client roster. It is assigned from
    // the authenticated link, never accepted as part of a user command.
    pub caller: usize,
    pub request: DurableRequest<Value>,
}

impl Intent {
    pub fn new<C: Serialize>(
        caller: usize,
        request: &DurableRequest<C>,
    ) -> Result<Self, DeliveryError> {
        Ok(Self {
            caller,
            request: DurableRequest::new(request.sequence, value(&request.command)?)
                .with_input(request.input),
        })
    }

    fn fingerprint(&self) -> Result<StateRoot, DeliveryError> {
        Ok(digest(&bytes(self)?))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Change {
    pub intent: Intent,
    // A replica with divergent application code must stop before voting
    // for the new state or publishing a result.
    pub expected: StateRoot,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    sequence: u64,
    fingerprint: StateRoot,
    reply: Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Model {
    scope: StateRoot,
    pub through: u64,
    state: Value,
    receipts: Vec<Option<Receipt>>,
}

impl Model {
    pub fn initial<A: DurableActor>(
        scope: StateRoot,
        clients: usize,
    ) -> Result<Self, DeliveryError> {
        let model = Self {
            scope,
            through: 0,
            state: value(&A::default())?,
            receipts: vec![None; clients],
        };
        model.validate::<A>(scope, 0, clients)?;
        Ok(model)
    }

    /// A restored image must describe this exact group and schema. Each
    /// command advances both a caller sequence and the global log once.
    pub fn validate<A: DurableActor>(
        &self,
        scope: StateRoot,
        through: u64,
        clients: usize,
    ) -> Result<(), DeliveryError> {
        if (self.scope, self.through, self.receipts.len()) != (scope, through, clients)
            || bytes(self)?.len() > MAX_SNAPSHOT
        {
            return Err(DeliveryError::Protocol);
        }
        if value(&decode::<A>(&self.state)?)? != self.state {
            return Err(DeliveryError::InvalidMessage);
        }
        let mut count = 0_u64;
        for receipt in self.receipts.iter().flatten() {
            if receipt.sequence == 0
                || value(&decode::<A::Reply>(&receipt.reply)?)? != receipt.reply
            {
                return Err(DeliveryError::InvalidMessage);
            }
            count = count
                .checked_add(receipt.sequence)
                .ok_or(DeliveryError::Protocol)?;
        }
        if count != through {
            return Err(DeliveryError::Protocol);
        }
        Ok(())
    }

    pub fn root(&self) -> Result<StateRoot, DeliveryError> {
        Ok(digest(&bytes(self)?))
    }

    /// Only an exact retry of the current sequence can bypass a new vote.
    pub fn cached(&self, intent: &Intent) -> Result<Option<Value>, DeliveryError> {
        let previous = self
            .receipts
            .get(intent.caller)
            .ok_or(DeliveryError::Denied)?;
        let seq = intent.request.sequence;
        if let Some(last) = previous {
            if seq == last.sequence {
                return if last.fingerprint == intent.fingerprint()? {
                    Ok(Some(last.reply.clone()))
                } else {
                    Err(DeliveryError::Conflict)
                };
            }
        }
        if previous
            .as_ref()
            .map_or(0, |last| last.sequence)
            .checked_add(1)
            != Some(seq)
        {
            return Err(DeliveryError::OutOfOrder);
        }
        Ok(None)
    }

    pub fn propose<A: DurableActor>(&self, intent: Intent) -> Result<Change, DeliveryError> {
        if bytes(&intent)?.len() > MAX_CHANGE {
            return Err(DeliveryError::TooLarge);
        }
        let expected = self.transition::<A>(&intent)?.root()?;
        let change = Change { intent, expected };
        if bytes(&change)?.len() > MAX_CHANGE {
            return Err(DeliveryError::TooLarge);
        }
        Ok(change)
    }

    pub fn replay<A: DurableActor>(&self, change: &Change) -> Result<Self, DeliveryError> {
        let next = self.transition::<A>(&change.intent)?;
        if next.root()? != change.expected {
            return Err(DeliveryError::Protocol);
        }
        Ok(next)
    }

    fn transition<A: DurableActor>(&self, intent: &Intent) -> Result<Self, DeliveryError> {
        if self.cached(intent)?.is_some() {
            return Err(DeliveryError::Conflict);
        }
        let mut state = decode::<A>(&self.state)?;
        let command = decode::<A::Command>(&intent.request.command)?;
        let reply = state.apply(command, intent.request.input);
        let mut next = self.clone();
        next.state = value(&state)?;
        let reply = value(&reply)?;
        if value(&decode::<A::Reply>(&reply)?)? != reply
            || value(&decode::<A>(&next.state)?)? != next.state
        {
            return Err(DeliveryError::InvalidMessage);
        }
        next.through = self
            .through
            .checked_add(1)
            .ok_or(DeliveryError::OutOfOrder)?;
        next.receipts[intent.caller] = Some(Receipt {
            sequence: intent.request.sequence,
            fingerprint: intent.fingerprint()?,
            reply,
        });
        if bytes(&next)?.len() > MAX_SNAPSHOT {
            return Err(DeliveryError::TooLarge);
        }
        Ok(next)
    }
}
