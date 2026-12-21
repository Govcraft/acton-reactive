//! Pure placement transitions. A call becomes visible to a worker only
//! after admission. Its replacement sees only an acknowledged checkpoint.
use super::{
    protocol::{wire, Image, Owner},
    PeerId,
};
use crate::{
    durable::{DurableActor, RecordedInput},
    prelude::{RemoteRequest, Request},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(super) struct Directory {
    pub epoch: u64,
    pub owner: Option<Owner>,
    pub pending: Option<[u8; 32]>,
    pub paused: bool,
    pub image: Image,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<[u8; 32]>,
    #[cfg(feature = "wasm")]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub staged: Option<[u8; 32]>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) enum Order {
    Assign {
        worker: PeerId,
        token: String,
        primary: PeerId,
    },
    Pause(bool),
    #[cfg(feature = "wasm")]
    Stage([u8; 32]),
    #[cfg(feature = "wasm")]
    Install([u8; 32]),
    Admit {
        epoch: u64,
        hash: [u8; 32],
    },
    Complete {
        epoch: u64,
        serial: u64,
        image: Image,
    },
}
wire!(Order, bool, "order");

impl DurableActor for Directory {
    const SCHEMA: &'static str = "acton.placement.v1";
    type Command = Order;
    type Reply = bool;

    fn apply(&mut self, order: Order, input: RecordedInput) -> bool {
        match order {
            Order::Assign {
                worker,
                token,
                primary,
            } if !self.paused && input.tick > self.epoch => {
                self.epoch = input.tick;
                self.pending = None;
                self.owner = Some(Owner {
                    worker,
                    token,
                    primary,
                    epoch: self.epoch,
                    view: input.seed,
                    code: self.code,
                });
            }
            #[cfg(feature = "wasm")]
            Order::Stage(hash) if self.pending.is_none() => {
                self.staged = Some(hash);
            }
            #[cfg(feature = "wasm")]
            Order::Install(hash) if self.staged == Some(hash) && self.pending.is_none() => {
                self.code = self.staged.take();
                self.owner = None;
            }
            Order::Pause(paused) => {
                self.paused = paused;
                self.owner = None;
                self.pending = None;
            }
            Order::Admit { epoch, hash }
                if self.matches(epoch, input.seed) && self.pending.is_none() =>
            {
                self.pending = Some(hash);
            }
            Order::Complete {
                epoch,
                serial,
                image,
            } if self.matches(epoch, input.seed)
                && self.pending.is_some()
                && serial.checked_add(1) == Some(input.tick) =>
            {
                self.image = image;
                self.pending = None;
            }
            _ => return false,
        }
        true
    }
}

impl Directory {
    fn matches(&self, epoch: u64, view: u64) -> bool {
        self.owner
            .as_ref()
            .is_some_and(|owner| (owner.epoch, owner.view) == (epoch, view))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn an_interrupted_call_cannot_commit_after_reassignment() {
        let mut state = Directory::default();
        let id = PeerId::from_bytes([0; 32]);
        let assign = Order::Assign {
            worker: id,
            token: "id".into(),
            primary: id,
        };
        let at = |tick| RecordedInput { tick, seed: 2 };
        let admit = Order::Admit {
            epoch: 1,
            hash: [1; 32],
        };
        let finish = |serial, n| Order::Complete {
            epoch: 1,
            serial,
            image: Image::Saved(json!(n)),
        };
        assert!(state.apply(assign.clone(), at(1)));
        assert!(state.apply(admit.clone(), at(2)));
        assert!(!state.clone().apply(admit.clone(), at(3)));
        assert!(state.apply(finish(2, 41), at(3)));
        assert!(state.apply(admit, at(5)));
        assert!(state.apply(assign, at(6)));
        assert!(!state.apply(finish(6, 42), at(7)));
        assert_eq!(state.image, Image::Saved(json!(41)));
        assert_eq!(state.epoch, 6);
    }
}
