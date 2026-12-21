//! Translate authorized actor operations into bounded device frames.
//! The gateway terminates node authentication. The application must
//! provision a trusted stream and a fresh session on each reconnect.

use std::{num::NonZeroU32, sync::Arc};

use acton_core::link::{frame_len, Frame, Kind, Route, HEADER_LEN, MAX_FRAME_LEN, MAX_PAYLOAD_LEN};
use futures_util::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    lock::Mutex,
};
use serde::{de::DeserializeOwned, Serialize};

use super::{DeliveryError, Export, RemoteMessage, RemoteRequest};

/// Encode a typed command into the compact format expected by the device.
/// Return the number of payload bytes used.
pub trait DevicePayload {
    /// Encode at most 64 bytes, without the link header.
    fn encode_payload(&self, output: &mut [u8; MAX_PAYLOAD_LEN]) -> Result<usize, DeliveryError>;
}

/// A remote request with a device-specific response codec.
pub trait DeviceRequest: DevicePayload + RemoteRequest
where
    Self::Response: DeserializeOwned,
{
    /// Decode the payload after the gateway verifies the entire route
    /// and the request correlation.
    fn decode_reply(payload: &[u8]) -> Result<Self::Response, DeliveryError>;
}

trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

struct Line {
    stream: Option<Box<dyn Stream>>,
    next: u32,
}

/// A single trusted stream shared by several device routes.
///
/// At most one operation may be in flight. On timeout, cancellation or
/// invalid framing the stream is retired. Provision a higher session ID
/// before reconnecting, including across resets.
#[derive(Clone)]
pub struct DeviceLink {
    session: NonZeroU32,
    line: Arc<Mutex<Line>>,
}

impl DeviceLink {
    /// Attach an already provisioned session to the gateway.
    pub fn new(
        session: NonZeroU32,
        stream: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
    ) -> Self {
        Self {
            session,
            line: Arc::new(Mutex::new(Line {
                stream: Some(Box::new(stream)),
                next: 0,
            })),
        }
    }

    const fn validate(&self, route: Route) -> Result<(), DeliveryError> {
        if self.session.get() != route.session() {
            return Err(DeliveryError::StaleRoute);
        }
        Ok(())
    }

    async fn exchange<T>(
        &self,
        route: Route,
        message: &(impl DevicePayload + Sync),
        kind: Kind,
        decode: impl FnOnce(&[u8]) -> Result<T, DeliveryError> + Send,
    ) -> Result<T, DeliveryError> {
        self.validate(route)?;
        let mut payload = [0; MAX_PAYLOAD_LEN];
        let len = message.encode_payload(&mut payload)?;
        let payload = payload.get(..len).ok_or(DeliveryError::TooLarge)?;
        let mut line = self.line.try_lock().ok_or(DeliveryError::Busy)?;
        line.next = line.next.checked_add(1).ok_or(DeliveryError::Unavailable)?;
        let call = match kind {
            Kind::Tell => Frame::tell(route, line.next, payload),
            Kind::Request => Frame::request(route, line.next, payload),
            _ => return Err(DeliveryError::Protocol),
        }
        .map_err(|_| DeliveryError::InvalidMessage)?;
        // Return the stream to the shared line only at a validated frame
        // boundary. A cancelled future drops its partial transaction.
        let mut stream = line.stream.take().ok_or(DeliveryError::Disconnected)?;
        let mut buffer = [0; MAX_FRAME_LEN];
        let n = call
            .encode(&mut buffer)
            .map_err(|_| DeliveryError::InvalidMessage)?;
        stream
            .write_all(&buffer[..n])
            .await
            .map_err(|_| DeliveryError::Disconnected)?;
        stream
            .flush()
            .await
            .map_err(|_| DeliveryError::Disconnected)?;
        stream
            .read_exact(&mut buffer[..HEADER_LEN])
            .await
            .map_err(|_| DeliveryError::Disconnected)?;
        let end = frame_len(&buffer[..HEADER_LEN]).map_err(|_| DeliveryError::Protocol)?;
        stream
            .read_exact(&mut buffer[HEADER_LEN..end])
            .await
            .map_err(|_| DeliveryError::Disconnected)?;
        let response = Frame::decode(&buffer[..end]).map_err(|_| DeliveryError::Protocol)?;
        if !response.is_response_to(call) {
            return Err(DeliveryError::Protocol);
        }
        line.stream = Some(stream);
        drop(line);
        if response.kind() == Kind::Rejected {
            return Err(DeliveryError::Unavailable);
        }
        decode(response.payload())
    }
}

impl Export {
    /// Register a compact one-way operation on a gateway export. The
    /// device must acknowledge admission for the remote send to succeed.
    pub fn device_message<M>(self, link: DeviceLink, route: Route) -> Result<Self, DeliveryError>
    where
        M: RemoteMessage + DevicePayload + DeserializeOwned,
    {
        link.validate(route)?;
        self.forward_message::<M, _, _>(move |_, message| {
            let link = link.clone();
            async move { link.exchange(route, &message, Kind::Tell, |_| Ok(())).await }
        })
    }

    /// Forward a typed remote request to a specific device registration.
    pub fn device_request<R>(self, link: DeviceLink, route: Route) -> Result<Self, DeliveryError>
    where
        R: DeviceRequest + DeserializeOwned,
        R::Response: Serialize + DeserializeOwned,
    {
        link.validate(route)?;
        self.forward::<R, _, _>(move |_, message| {
            let link = link.clone();
            async move {
                link.exchange(route, &message, Kind::Request, R::decode_reply)
                    .await
            }
        })
    }
}
