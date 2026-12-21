//! Shared wire encoding, storage keys and service ownership.
use crate::{
    distributed::{bounded_value, AgentUri, DeliveryError},
    runtime::{mpsc::error::TrySendError, sync::CancellationToken},
};
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::io;

pub(super) fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

pub(super) fn bytes<T: Serialize>(item: &T) -> Result<Vec<u8>, DeliveryError> {
    serde_json::to_vec(item).map_err(|_| DeliveryError::InvalidMessage)
}

pub(super) fn value<T: Serialize>(item: &T) -> Result<Value, DeliveryError> {
    // A command can be nested in a log suffix, snapshot or view change
    // before the whole protocol message is itself wrapped for transport.
    let mut item = bounded_value(item, 96)?;
    item.sort_all_objects();
    Ok(item)
}

pub(super) fn endpoint(kind: &str, address: &AgentUri, scope: [u8; 32]) -> io::Result<AgentUri> {
    let prefix = u128::from_be_bytes(scope[..16].try_into().map_err(invalid)?);
    AgentUri::parse(&format!(
        "agent://acton.invalid/{kind}/g{prefix:032x}/{}",
        address.agent_id()
    ))
    .map_err(invalid)
}

pub(super) fn invalid(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, error.to_string())
}

pub(super) struct Lease(pub CancellationToken);

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub(super) const fn rejected<T>(reason: &TrySendError<T>) -> DeliveryError {
    match reason {
        TrySendError::Full(_) => DeliveryError::Busy,
        TrySendError::Closed(_) => DeliveryError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn actor_state_must_fit_the_journal_decoder_with_room_for_the_envelope() {
        let nest = |levels| (0..levels).fold(Value::Null, |v, _| Value::Array(vec![v]));
        let accepted = value(&nest(96)).unwrap();
        let image = bytes(&[&accepted]).unwrap();
        assert_eq!(
            serde_json::from_slice::<Vec<Value>>(&image).unwrap(),
            [accepted]
        );
        assert_eq!(value(&nest(128)), Err(DeliveryError::TooLarge));
    }
}
