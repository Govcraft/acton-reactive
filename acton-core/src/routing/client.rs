use core::future::Future;

use maitake_sync::Mutex;

use super::{
    wire::{self, Fragment, Part, DIRECTORY, MAX_SELECTOR},
    Error, Payload, Rpc,
};
use crate::link::{Frame, Kind, Route, MAX_FRAME_LEN, MAX_PAYLOAD_LEN};

/// One transport transaction with an authenticated gateway.
///
/// Send the request and write the complete decoded reply frame (including
/// its header) to `response`. Return the frame's encoded length. Authenticate
/// the peer and enforce the deadline in the transport. On a lossy link,
/// retransmit the same request with a fresh packet counter. A timeout or
/// cancellation never authorizes execution of a new operation.
pub trait Exchange {
    /// Exchange one frame. The client checks direction, route and correlation.
    fn exchange(
        &mut self,
        request: Frame<'_>,
        response: &mut [u8; MAX_FRAME_LEN],
    ) -> impl Future<Output = Result<usize, Error>>;
}

/// One serial device session shared by any number of typed references.
///
/// `MAX` bounds the size in bytes of each request and response separately.
/// Larger values than one frame are fragmented automatically. URI discovery
/// has its own independent bound. A competing request returns [`Error::Busy`].
/// The transport stays borrowed only until the operation ends or is dropped.
pub struct Client<T, const MAX: usize = 128> {
    connection: Mutex<Connection<T>>,
}

struct Connection<T> {
    transport: T,
    directory: Route,
    correlation: u32,
}

impl<T, const MAX: usize> Client<T, MAX> {
    /// Bind the transport to a fresh nonzero session.
    pub fn new(transport: T, session: u32) -> Result<Self, Error> {
        if MAX > usize::from(u16::MAX) {
            return Err(Error::TooLarge);
        }
        Ok(Self {
            connection: Mutex::new(Connection {
                transport,
                directory: Route::new(session, DIRECTORY, 1)?,
                correlation: 0,
            }),
        })
    }

    /// Invalidate all cached routes on the next call. Increase the session
    /// after reconnecting. This does not reset secure packet counters.
    pub fn reconnect(&self, session: u32) -> Result<(), Error> {
        let mut conn = self.connection.try_lock().ok_or(Error::Busy)?;
        if session <= conn.directory.session() {
            return Err(Error::Stale);
        }
        conn.directory = Route::new(session, DIRECTORY, 1)?;
        conn.correlation = 0;
        Ok(())
    }

    /// Recover the transport, including any live authentication state.
    pub fn into_inner(self) -> T {
        self.connection.into_inner().transport
    }
}

impl<T: Exchange, const MAX: usize> Client<T, MAX> {
    /// Make a single typed request. For repeated calls use an
    /// [`ActorRef`](super::ActorRef) to cache the resolved route.
    pub async fn ask<R: Rpc>(&self, uri: &str, request: R) -> Result<R::Response, Error> {
        self.call(uri, &mut None, request).await
    }

    pub(super) async fn call<R: Rpc>(
        &self,
        uri: &str,
        cached: &mut Option<Route>,
        request: R,
    ) -> Result<R::Response, Error> {
        let mut input = [0; MAX];
        let n = request.encode(&mut input)?;
        let request = input.get(..n).ok_or(Error::TooLarge)?;
        let mut output = [0; MAX];
        let n = self
            .invoke(uri, R::NAME, cached, Transfer::Invoke, request, &mut output)
            .await?;
        R::Response::decode(&output[..n])
    }

    pub(super) async fn invoke(
        &self,
        uri: &str,
        operation: &str,
        cached: &mut Option<Route>,
        transfer: Transfer,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<usize, Error> {
        if input.len() > MAX || output.len() > MAX {
            return Err(Error::TooLarge);
        }
        let mut conn = self.connection.try_lock().ok_or(Error::Busy)?;
        let route = match *cached {
            Some(route) if route.session() == conn.directory.session() => route,
            _ => conn.resolve(uri, operation).await?,
        };
        *cached = Some(route);
        match conn.transfer(route, transfer, input, output).await? {
            Received::Answer(n) => Ok(n),
            Received::Expired => {
                // The directory certifies no handler was invoked. Only this
                // response allows an automatic second dispatch.
                *cached = None;
                let fresh = conn.resolve(uri, operation).await?;
                *cached = Some(fresh);
                match conn.transfer(fresh, transfer, input, output).await? {
                    Received::Answer(n) => Ok(n),
                    Received::Expired => {
                        *cached = None;
                        Err(Error::Stale)
                    }
                }
            }
        }
    }
}

#[derive(Clone, Copy)]
pub(super) enum Transfer {
    Resolve,
    Invoke,
    Deliver,
}

impl Transfer {
    const fn wrap(self, f: Fragment<'_>) -> Part<'_> {
        match self {
            Self::Resolve => Part::Resolve(f),
            Self::Invoke => Part::Invoke(f),
            Self::Deliver => Part::Deliver(f),
        }
    }
}

enum Received {
    Answer(usize),
    Expired,
}

impl<T: Exchange> Connection<T> {
    async fn resolve(&mut self, uri: &str, operation: &str) -> Result<Route, Error> {
        let mut name = [0; MAX_SELECTOR];
        let n = wire::selector(uri, operation, &mut name)?;
        let mut result = [0; 3];
        match self
            .transfer(self.directory, Transfer::Resolve, &name[..n], &mut result)
            .await?
        {
            Received::Answer(3) if result[0] < DIRECTORY - 1 => Route::new(
                self.directory.session(),
                result[0],
                u16::from_le_bytes([result[1], result[2]]),
            )
            .map_err(Into::into),
            _ => Err(Error::Invalid),
        }
    }

    async fn exchange<'b>(
        &mut self,
        route: Route,
        part: Part<'_>,
        buf: &'b mut [u8; MAX_FRAME_LEN],
    ) -> Result<Part<'b>, Error> {
        let mut payload = [0; MAX_PAYLOAD_LEN];
        let request = Frame::request(route, self.correlation, part.encode(&mut payload))?;
        let length = self.transport.exchange(request, buf).await?;
        let frame = Frame::decode(buf.get(..length).ok_or(Error::TooLarge)?)?;
        if !frame.is_response_to(request) {
            return Err(Error::Stale);
        }
        if frame.kind() == Kind::Rejected {
            return Err(Error::Denied);
        }
        match Part::decode(frame.payload())? {
            Part::Failed(error) => Err(error),
            answer => Ok(answer),
        }
    }

    async fn transfer(
        &mut self,
        route: Route,
        kind: Transfer,
        input: &[u8],
        output: &mut [u8],
    ) -> Result<Received, Error> {
        self.correlation = self.correlation.checked_add(1).ok_or(Error::Exhausted)?;
        let mut buf = [0; MAX_FRAME_LEN];
        let mut offset = 0;
        let mut part = loop {
            let piece = Fragment::at(input, offset)?;
            match self.exchange(route, kind.wrap(piece), &mut buf).await? {
                Part::Continue(next) if !piece.is_last() && next == piece.end() => offset = next,
                Part::Output(first) if piece.is_last() && first.offset() == 0 => break first,
                Part::Expired => return Ok(Received::Expired),
                _ => return Err(Error::Invalid),
            }
        };
        let total = part.total();
        if usize::from(total) > output.len() {
            return Err(Error::TooLarge);
        }
        loop {
            let end = part.end();
            output[usize::from(part.offset())..usize::from(end)].copy_from_slice(part.bytes());
            if part.is_last() {
                return Ok(Received::Answer(usize::from(total)));
            }
            let Part::Output(next) = self.exchange(route, Part::Fetch(end), &mut buf).await? else {
                return Err(Error::Invalid);
            };
            if next.total() != total || next.offset() != end {
                return Err(Error::OutOfOrder);
            }
            part = next;
        }
    }
}
