//! Length-delimited frames carried only over a mutually authenticated link.

use std::{future::Future, net::SocketAddr, time::Duration};

use futures_util::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, FutureExt};
use serde::{Deserialize, Serialize};

use super::{
    export::{Invocation, Response},
    DeliveryError, PeerId,
};
use crate::prelude::Clock;

pub(super) const MAX_EXPORTS: usize = 128;
pub(super) const MAX_IN_FLIGHT: usize = 32;
pub(super) const MAX_WAIT: Duration = Duration::from_secs(60);
const MAX_FRAME: usize = 256 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offer {
    pub address: String,
    pub grant: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Frame {
    Directory(Vec<Offer>),
    Introductions {
        offers: Vec<Offer>,
        port: u16,
        peers: Vec<(PeerId, SocketAddr)>,
    },
    Call {
        id: u64,
        timeout_ms: u64,
        call: Invocation,
    },
    Answer {
        id: u64,
        result: Response,
    },
    Heartbeat,
}

pub(super) struct Packet(Vec<u8>);

impl Packet {
    pub fn encode(frame: &Frame) -> Result<Self, DeliveryError> {
        let body = serde_json::to_vec(frame).map_err(|_| DeliveryError::InvalidMessage)?;
        if body.len() > MAX_FRAME {
            return Err(DeliveryError::TooLarge);
        }
        Ok(Self(body))
    }

    pub async fn write<W: AsyncWrite + Unpin>(&self, output: &mut W) -> Result<(), DeliveryError> {
        let length = u32::try_from(self.0.len()).map_err(|_| DeliveryError::TooLarge)?;
        output
            .write_all(&length.to_be_bytes())
            .await
            .map_err(|_| DeliveryError::Disconnected)?;
        output
            .write_all(&self.0)
            .await
            .map_err(|_| DeliveryError::Disconnected)?;
        output
            .flush()
            .await
            .map_err(|_| DeliveryError::Disconnected)
    }
}

pub(super) async fn read<R: AsyncRead + Unpin>(input: &mut R) -> Result<Frame, DeliveryError> {
    let mut prefix = [0; 4];
    input
        .read_exact(&mut prefix)
        .await
        .map_err(|_| DeliveryError::Disconnected)?;
    let size = u32::from_be_bytes(prefix) as usize;
    if !(1..=MAX_FRAME).contains(&size) {
        return Err(DeliveryError::Protocol);
    }
    let mut body = vec![0; size];
    input
        .read_exact(&mut body)
        .await
        .map_err(|_| DeliveryError::Disconnected)?;
    serde_json::from_slice(&body).map_err(|_| DeliveryError::Protocol)
}

pub async fn within<T>(
    clock: &dyn Clock,
    duration: Duration,
    operation: impl Future<Output = Result<T, DeliveryError>>,
) -> Result<T, DeliveryError> {
    let deadline = clock
        .now()
        .checked_add(duration)
        .ok_or(DeliveryError::Timeout)?;
    let timer = clock.timer(deadline).fuse();
    let operation = operation.fuse();
    futures_util::pin_mut!(operation, timer);
    futures_util::select_biased! {
        () = timer => Err(DeliveryError::Timeout),
        value = operation => value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runtime;
    use futures_util::io::Cursor;

    #[test]
    fn finite_numeric_inputs_survive_the_wire_bit_for_bit() {
        runtime::block_on(async {
            for offset in 0..1024 {
                let bits = 1.0_f64.to_bits() + offset;
                let result = Ok(serde_json::Value::from(f64::from_bits(bits)));
                let packet = Packet::encode(&Frame::Answer { id: 1, result }).unwrap();
                let mut stream = Cursor::new(Vec::new());
                packet.write(&mut stream).await.unwrap();
                stream.set_position(0);
                let Frame::Answer {
                    result: Ok(value), ..
                } = read(&mut stream).await.unwrap()
                else {
                    panic!("expected a successful reply");
                };
                assert_eq!(value.as_f64().unwrap().to_bits(), bits);
            }
        });
    }

    #[test]
    fn lengths_are_checked_before_allocating_or_reading_a_body() {
        runtime::block_on(async {
            for size in [0_u32, 262_145, u32::MAX] {
                let mut cursor = Cursor::new(size.to_be_bytes());
                assert!(matches!(
                    read(&mut cursor).await,
                    Err(DeliveryError::Protocol)
                ));
                assert_eq!(cursor.position(), 4);
            }
            let mut truncated = Cursor::new([0, 0, 0, 2, 1]);
            assert!(matches!(
                read(&mut truncated).await,
                Err(DeliveryError::Disconnected)
            ));
            let mut invalid = Cursor::new([0, 0, 0, 2, b'{', b'}']);
            assert!(matches!(
                read(&mut invalid).await,
                Err(DeliveryError::Protocol)
            ));
        });
    }
}
