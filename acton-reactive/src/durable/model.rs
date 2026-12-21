//! Deterministic application state, command admission and replay.

use super::shared::{bytes, digest, value};
use acton_consensus::StateRoot;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;

use super::{
    group::Group,
    outbox::{self, Queue},
    DurableActor, DurableRequest, Outbox,
};
use crate::distributed::DeliveryError;

// Even with JSON's expansion of a byte array, a complete snapshot and
// eight retained operations fit in one 256 KiB transport frame.
pub(super) const MAX_SNAPSHOT: usize = 32 * 1024;
pub(super) const MAX_CHANGE: usize = 8 * 1024;
pub(super) const SNAPSHOT_INTERVAL: u64 = 8;

fn decode<T: DeserializeOwned>(item: &Value) -> Result<T, DeliveryError> {
    serde_json::from_value(item.clone()).map_err(|_| DeliveryError::InvalidMessage)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(super) enum Intent {
    // The authenticated link determines this ordinary or logical caller.
    Apply {
        caller: usize,
        request: DurableRequest<Value>,
    },
    // Only the local delivery driver can propose acknowledgements.
    Confirm {
        destination: usize,
        sequence: u64,
    },
}

impl Intent {
    pub fn valid(&self, group: &Group) -> bool {
        match self {
            Self::Apply { caller, request } => {
                *caller < group.caller_count() && request.target.is_none()
            }
            Self::Confirm {
                destination,
                sequence,
            } => *destination < group.routes.outgoing.len() && *sequence > 0,
        }
    }

    pub fn new<C: Serialize>(
        caller: usize,
        request: &DurableRequest<C>,
    ) -> Result<Self, DeliveryError> {
        Ok(Self::Apply {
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub queues: Vec<Queue>,
}

impl Model {
    pub fn initial<A: DurableActor>(group: &Group) -> Result<Self, DeliveryError> {
        let model = Self {
            scope: group.scope,
            through: 0,
            state: value(&A::default())?,
            receipts: vec![None; group.caller_count()],
            queues: vec![Queue::default(); group.routes.outgoing.len()],
        };
        model.validate::<A>(group, 0)?;
        Ok(model)
    }

    /// A restored image must describe this exact group and schema. Each
    /// command advances both a caller sequence and the global log once.
    pub fn validate<A: DurableActor>(
        &self,
        group: &Group,
        through: u64,
    ) -> Result<(), DeliveryError> {
        if (self.scope, self.through, self.receipts.len())
            != (group.scope, through, group.caller_count())
            || self.queues.len() != group.routes.outgoing.len()
            || bytes(self)?.len() > MAX_SNAPSHOT
        {
            return Err(DeliveryError::Protocol);
        }
        if value(&decode::<A>(&self.state)?)? != self.state {
            return Err(DeliveryError::InvalidMessage);
        }
        let mut count = outbox::validate(&self.queues)?;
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

    pub fn read<A: DurableActor>(&self) -> Result<A, DeliveryError> {
        decode(&self.state)
    }

    pub fn sequence(&self, caller: usize) -> u64 {
        self.receipts[caller]
            .as_ref()
            .map_or(0, |receipt| receipt.sequence)
    }

    pub fn root(&self) -> Result<StateRoot, DeliveryError> {
        Ok(digest(&bytes(self)?))
    }

    /// Only an exact retry of the current sequence can bypass a new vote.
    pub fn cached(&self, intent: &Intent) -> Result<Option<Value>, DeliveryError> {
        let (caller, seq) = match intent {
            Intent::Apply { caller, request } => (*caller, request.sequence),
            Intent::Confirm {
                destination,
                sequence,
            } => {
                let queue = self.queues.get(*destination).ok_or(DeliveryError::Denied)?;
                return Ok(queue.acknowledged(*sequence)?.then_some(Value::Null));
            }
        };
        let previous = self.receipts.get(caller).ok_or(DeliveryError::Denied)?;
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

    pub fn propose<A: DurableActor>(
        &self,
        group: &Group,
        intent: Intent,
    ) -> Result<Change, DeliveryError> {
        if bytes(&intent)?.len() > MAX_CHANGE {
            return Err(DeliveryError::TooLarge);
        }
        let expected = self.transition::<A>(group, &intent)?.root()?;
        let change = Change { intent, expected };
        if bytes(&change)?.len() > MAX_CHANGE {
            return Err(DeliveryError::TooLarge);
        }
        Ok(change)
    }

    pub fn replay<A: DurableActor>(
        &self,
        group: &Group,
        change: &Change,
    ) -> Result<Self, DeliveryError> {
        let next = self.transition::<A>(group, &change.intent)?;
        if next.root()? != change.expected {
            return Err(DeliveryError::Protocol);
        }
        Ok(next)
    }

    fn transition<A: DurableActor>(
        &self,
        group: &Group,
        intent: &Intent,
    ) -> Result<Self, DeliveryError> {
        if !intent.valid(group) || self.cached(intent)?.is_some() {
            return Err(DeliveryError::Conflict);
        }
        let mut next = self.clone();
        next.through = self
            .through
            .checked_add(1)
            .ok_or(DeliveryError::OutOfOrder)?;
        match intent {
            Intent::Confirm {
                destination,
                sequence,
            } => next.queues[*destination].confirm(*sequence)?,
            Intent::Apply { caller, request } => {
                let mut state = decode::<A>(&self.state)?;
                let command = decode::<A::Command>(&request.command)?;
                let reply = state.apply(command.clone(), request.input);
                let mut outputs = Outbox::new(&group.routes, &mut next.queues);
                state.emit(&command, request.input, &reply, &mut outputs)?;
                outputs.finish()?;
                next.state = value(&state)?;
                let reply = value(&reply)?;
                if value(&decode::<A::Reply>(&reply)?)? != reply
                    || value(&decode::<A>(&next.state)?)? != next.state
                {
                    return Err(DeliveryError::InvalidMessage);
                }
                next.receipts[*caller] = Some(Receipt {
                    sequence: request.sequence,
                    fingerprint: intent.fingerprint()?,
                    reply,
                });
            }
        }
        if bytes(&next)?.len() > MAX_SNAPSHOT {
            return Err(DeliveryError::TooLarge);
        }
        Ok(next)
    }
}
