use acton_core::link::{
    Error, Frame, Kind, Route,
    datagram::{Channel, MAX_PACKET_LEN, Role},
};
use heapless::Deque;

use crate::{CAPACITY, NORMAL};

pub type Packet = [u8; MAX_PACKET_LEN];

// Routing uses aliases 1..=253 and reserves 255 for discovery. Readings
// have their own retry and acknowledgement rules on the same channel.
const TELEMETRY: u8 = 254;

#[derive(Debug, PartialEq, Eq)]
pub enum Incoming<'a> {
    Reading(Frame<'a>, Observation),
    Rpc(Frame<'a>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Response<'a> {
    Recorded(Decision),
    Rpc(Frame<'a>),
}

/// Observed after the reply using the sequence processed by the local
/// handler, independently of which placement the application requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Execution {
    Board = 0,
    Gateway = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Observation {
    pub sequence: u32,
    pub degrees: u8,
    pub limit: u8,
    pub alarm: bool,
    pub signal: Option<i8>,
    pub dropped: u32,
    pub execution: Execution,
}

impl Observation {
    fn encode(self) -> [u8; 9] {
        let mut bytes = [
            self.degrees,
            self.limit,
            u8::from(self.alarm),
            self.signal.unwrap_or(i8::MIN).to_le_bytes()[0],
            0,
            0,
            0,
            0,
            self.execution as u8,
        ];
        bytes[4..8].copy_from_slice(&self.dropped.to_be_bytes());
        bytes
    }

    fn decode(frame: Frame<'_>) -> Option<Self> {
        let [degrees, limit, alarm, signal, a, b, c, d, execution] = *frame.payload() else {
            return None;
        };
        let strength = i8::from_le_bytes([signal]);
        if frame.kind() != Kind::Request
            || alarm != u8::from(degrees >= limit)
            || !(1..=100).contains(&limit)
        {
            return None;
        }
        Some(Self {
            sequence: frame.correlation(),
            degrees,
            limit,
            alarm: alarm == 1,
            signal: (strength != i8::MIN).then_some(strength),
            dropped: u32::from_be_bytes([a, b, c, d]),
            execution: match execution {
                0 => Execution::Board,
                1 if strength != i8::MIN => Execution::Gateway,
                _ => return None,
            },
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decision {
    pub limit: u8,
    pub disconnect: bool,
}

/// Preserve the oldest unacknowledged samples. Local alarms continue when
/// the buffer is full. The next accepted reading carries a loss count.
pub struct Backlog {
    queue: Deque<Observation, CAPACITY>,
    limit: u8,
    dropped: u32,
}

impl Default for Backlog {
    fn default() -> Self {
        Self {
            queue: Deque::new(),
            limit: NORMAL,
            dropped: 0,
        }
    }
}

impl Backlog {
    pub fn record(&mut self, mut sample: Observation) {
        sample.dropped = self.dropped;
        if self.queue.push_back(sample).is_err() {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
    pub fn front(&self) -> Option<Observation> {
        self.queue.front().copied()
    }
    pub const fn limit(&self) -> u8 {
        self.limit
    }
    pub fn pending(&self) -> usize {
        self.queue.len()
    }
}

/// One provisioning epoch. Wi-Fi reconnects only change the route. The
/// encryption channel keeps its counters across all of those reconnects.
pub struct Transport {
    channel: Channel,
    session: u32,
}

impl Transport {
    pub fn device(key: &[u8; 32]) -> Self {
        Self {
            channel: Channel::new(Role::Device, key),
            session: 0,
        }
    }
    pub fn gateway(key: &[u8; 32]) -> Self {
        Self {
            channel: Channel::new(Role::Gateway, key),
            session: 0,
        }
    }

    pub fn connected(&mut self) -> Result<u32, Error> {
        self.session = self.session.checked_add(1).ok_or(Error::Exhausted)?;
        Ok(self.session)
    }

    pub fn send<'a>(
        &mut self,
        sample: Observation,
        output: &'a mut Packet,
    ) -> Result<&'a [u8], Error> {
        let route = Route::new(self.session, TELEMETRY, 1)?;
        let bytes = sample.encode();
        self.channel
            .seal(Frame::request(route, sample.sequence, &bytes)?, output)
    }

    /// Seal either end of an RPC with the same counters as the reading stream.
    pub fn seal_rpc<'a>(
        &mut self,
        frame: Frame<'_>,
        output: &'a mut Packet,
    ) -> Result<&'a [u8], Error> {
        if frame.route().session() != self.session || frame.route().alias() == TELEMETRY {
            return Err(Error::Stale);
        }
        self.channel.seal(frame, output)
    }

    /// For senders that only submit readings and expect no other responses.
    pub fn accept(&mut self, packet: &mut [u8], backlog: &mut Backlog) -> Result<Decision, Error> {
        match self.accept_packet(packet, backlog)? {
            Response::Recorded(ack) => Ok(ack),
            Response::Rpc(_) => Err(Error::Stale),
        }
    }

    pub fn accept_packet<'a>(
        &mut self,
        packet: &'a mut [u8],
        backlog: &mut Backlog,
    ) -> Result<Response<'a>, Error> {
        let reply = self.channel.open(packet)?;
        if reply.route().session() != self.session {
            return Err(Error::Stale);
        }
        if reply.route().alias() != TELEMETRY {
            return Ok(Response::Rpc(reply));
        }
        let front = backlog.front().ok_or(Error::Stale)?;
        let original =
            Frame::request(Route::new(self.session, TELEMETRY, 1)?, front.sequence, &[])?;
        if !reply.is_response_to(original) || reply.kind() != Kind::Reply {
            return Err(Error::Stale);
        }
        let [limit @ 1..=100, flag @ 0..=1] = *reply.payload() else {
            return Err(Error::Payload);
        };
        backlog.queue.pop_front();
        backlog.limit = limit;
        Ok(Response::Recorded(Decision {
            limit,
            disconnect: flag == 1,
        }))
    }

    pub fn receive<'a>(&mut self, packet: &'a mut [u8]) -> Result<(Frame<'a>, Observation), Error> {
        match self.receive_packet(packet)? {
            Incoming::Reading(call, sample) => Ok((call, sample)),
            Incoming::Rpc(_) => Err(Error::Stale),
        }
    }

    pub fn receive_packet<'a>(&mut self, packet: &'a mut [u8]) -> Result<Incoming<'a>, Error> {
        let call = self.channel.open(packet)?;
        let route = call.route();
        if route.session() < self.session {
            return Err(Error::Stale);
        }
        let incoming = if route.alias() == TELEMETRY {
            if route.generation() != 1 {
                return Err(Error::Stale);
            }
            Incoming::Reading(call, Observation::decode(call).ok_or(Error::Payload)?)
        } else {
            Incoming::Rpc(call)
        };
        self.session = route.session();
        Ok(incoming)
    }

    pub fn answer<'a>(
        &mut self,
        call: Frame<'_>,
        control: Decision,
        output: &'a mut Packet,
    ) -> Result<&'a [u8], Error> {
        let bytes = [control.limit, u8::from(control.disconnect)];
        self.channel.seal(call.reply(&bytes)?, output)
    }
}
