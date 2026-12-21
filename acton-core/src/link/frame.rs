use super::{Error, Route};

/// Wire version implemented by this codec.
pub const VERSION: u8 = 1;
/// Fixed bytes before the application payload.
pub const HEADER_LEN: usize = 14;
/// Largest application payload in bytes.
pub const MAX_PAYLOAD_LEN: usize = 64;
/// Storage sufficient to encode any version-one packet.
pub const MAX_FRAME_LEN: usize = HEADER_LEN + MAX_PAYLOAD_LEN;

/// The purpose and direction of a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// One-way delivery, acknowledged at mailbox admission.
    Tell = 1,
    /// Ask the actor for one reply.
    Request = 2,
    /// The actor's response to a request.
    Reply = 3,
    /// A tell entered the mailbox. Processing may still be pending.
    Accepted = 4,
    /// The device could not complete the operation.
    Rejected = 5,
}

/// Read the packet length from a prefix of at least three bytes.
///
/// A stream transport can read the header first, then exactly the remaining
/// bytes into a fixed buffer. Discard an invalid record at the transport
/// boundary before accepting another frame.
pub const fn frame_len(prefix: &[u8]) -> Result<usize, Error> {
    let [version, _, len, ..] = prefix else {
        return Err(Error::Length);
    };
    if *version != VERSION {
        return Err(Error::Version);
    }
    if *len as usize > MAX_PAYLOAD_LEN {
        return Err(Error::TooLarge);
    }
    Ok(HEADER_LEN + *len as usize)
}

/// A validated header and a borrowed application payload.
///
/// Version one starts with version, kind, payload length and alias (one
/// byte each), followed by little-endian session (4), generation (2) and
/// correlation ID (4). Keep correlation IDs unique for a route while late
/// responses are possible. Advance the route before reusing IDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame<'a> {
    kind: Kind,
    route: Route,
    correlation: u32,
    payload: &'a [u8],
}

impl<'a> Frame<'a> {
    /// Prepare a one-way message for mailbox admission.
    pub const fn tell(route: Route, correlation: u32, payload: &'a [u8]) -> Result<Self, Error> {
        Self::new(Kind::Tell, route, correlation, payload)
    }

    /// Prepare a request expecting a correlated reply.
    pub const fn request(route: Route, correlation: u32, payload: &'a [u8]) -> Result<Self, Error> {
        Self::new(Kind::Request, route, correlation, payload)
    }

    pub(super) const fn new(
        kind: Kind,
        route: Route,
        correlation: u32,
        payload: &'a [u8],
    ) -> Result<Self, Error> {
        if correlation == 0 {
            return Err(Error::InvalidId);
        }
        if payload.len() > MAX_PAYLOAD_LEN {
            return Err(Error::TooLarge);
        }
        if matches!(kind, Kind::Accepted | Kind::Rejected) && !payload.is_empty() {
            return Err(Error::Payload);
        }
        Ok(Self {
            kind,
            route,
            correlation,
            payload,
        })
    }

    /// Decode exactly one complete packet. No payload is copied.
    pub fn decode(bytes: &'a [u8]) -> Result<Self, Error> {
        if frame_len(bytes)? != bytes.len() {
            return Err(Error::Length);
        }
        let kind = match bytes[1] {
            1 => Kind::Tell,
            2 => Kind::Request,
            3 => Kind::Reply,
            4 => Kind::Accepted,
            5 => Kind::Rejected,
            _ => return Err(Error::Kind),
        };
        let route = Route::new(
            u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]),
            bytes[3],
            u16::from_le_bytes([bytes[8], bytes[9]]),
        )?;
        let correlation = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]);
        Self::new(kind, route, correlation, &bytes[HEADER_LEN..])
    }

    /// Write exactly one packet and return the number of bytes written.
    /// Insufficient space leaves the output untouched.
    pub fn encode(self, output: &mut [u8]) -> Result<usize, Error> {
        let len = u8::try_from(self.payload.len()).map_err(|_| Error::TooLarge)?;
        let packet = output
            .get_mut(..HEADER_LEN + self.payload.len())
            .ok_or(Error::Length)?;
        packet[..4].copy_from_slice(&[VERSION, self.kind as u8, len, self.route.alias]);
        packet[4..8].copy_from_slice(&self.route.session.to_le_bytes());
        packet[8..10].copy_from_slice(&self.route.generation.to_le_bytes());
        packet[10..HEADER_LEN].copy_from_slice(&self.correlation.to_le_bytes());
        packet[HEADER_LEN..].copy_from_slice(self.payload);
        Ok(packet.len())
    }

    /// Return an actor response using the original route and correlation.
    pub const fn reply(self, payload: &[u8]) -> Result<Frame<'_>, Error> {
        if !matches!(self.kind, Kind::Request) {
            return Err(Error::Kind);
        }
        Frame::new(Kind::Reply, self.route, self.correlation, payload)
    }

    /// Return an empty refusal for an unsuccessful tell or request.
    pub const fn reject(self) -> Result<Frame<'static>, Error> {
        if !matches!(self.kind, Kind::Tell | Kind::Request) {
            return Err(Error::Kind);
        }
        Frame::new(Kind::Rejected, self.route, self.correlation, &[])
    }

    /// Match direction, operation, exact registration and correlation.
    pub fn is_response_to(self, original: Frame<'_>) -> bool {
        matches!(
            (original.kind, self.kind),
            (Kind::Tell, Kind::Accepted | Kind::Rejected)
                | (Kind::Request, Kind::Reply | Kind::Rejected)
        ) && self.route == original.route
            && self.correlation == original.correlation
    }

    /// The packet's operation.
    pub const fn kind(self) -> Kind {
        self.kind
    }

    /// The registration selected by the sender.
    pub const fn route(self) -> Route {
        self.route
    }

    /// The identifier that links a packet to its response.
    pub const fn correlation(self) -> u32 {
        self.correlation
    }

    /// Borrow the complete application payload.
    pub const fn payload(self) -> &'a [u8] {
        self.payload
    }
}
