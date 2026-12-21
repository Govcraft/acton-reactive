//! Authenticated device datagrams over an untrusted, lossy transport.
//!
//! Provision a **fresh, random 32-byte key** privately for a single pair of
//! endpoints. Construct exactly one channel per role with this key. Keep the
//! channels alive through transport interruptions. If either endpoint loses
//! its counters (including a reboot), provision a new key at both ends.
//!
//! Each packet carries a big-endian sequence, one encrypted Acton frame and
//! an RFC 8439 tag. The role and sequence form the 96-bit nonce. The receiver
//! only accepts increasing sequences. Retry a lost request by sealing another
//! packet with the same application identifier. The application owns request
//! deduplication, session rotation and authorization.

use chacha20poly1305::{AeadInOut, ChaCha20Poly1305, KeyInit, Nonce, Tag};

use super::{Error, Frame, HEADER_LEN, MAX_FRAME_LEN};

const DOMAIN: &[u8] = b"acton.link.datagram.v1";
const SEQUENCE: usize = 8;
const TAG: usize = 16;

/// Size of a buffer that fits any protected frame.
pub const MAX_PACKET_LEN: usize = SEQUENCE + MAX_FRAME_LEN + TAG;

/// One endpoint of a point-to-point channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Role {
    /// The device endpoint.
    Device,
    /// The gateway endpoint.
    Gateway,
}

impl Role {
    const fn peer(self) -> Self {
        match self {
            Self::Device => Self::Gateway,
            Self::Gateway => Self::Device,
        }
    }

    fn nonce(self, sequence: u64) -> Nonce {
        let mut nonce = Nonce::default();
        nonce[0] = match self {
            Self::Device => 1,
            Self::Gateway => 2,
        };
        nonce[4..].copy_from_slice(&sequence.to_be_bytes());
        nonce
    }
}

/// A non-cloneable sender and receiver with independent counters.
pub struct Channel {
    cipher: ChaCha20Poly1305,
    role: Role,
    sent: u64,
    received: u64,
}

impl Channel {
    /// Begin one provisioning epoch. Never supply a previous epoch's key.
    pub fn new(role: Role, key: &[u8; 32]) -> Self {
        Self {
            cipher: ChaCha20Poly1305::new(key.into()),
            role,
            sent: 0,
            received: 0,
        }
    }

    /// Encode and encrypt a frame. Send only the returned packet prefix.
    pub fn seal<'a>(
        &mut self,
        frame: Frame<'_>,
        buffer: &'a mut [u8; MAX_PACKET_LEN],
    ) -> Result<&'a [u8], Error> {
        let next = self.sent.checked_add(1).ok_or(Error::Exhausted)?;
        let (prefix, body) = buffer.split_at_mut(SEQUENCE);
        let len = frame.encode(body)?;
        prefix.copy_from_slice(&next.to_be_bytes());
        self.sent = next;
        let tag = self
            .cipher
            .encrypt_inout_detached(&self.role.nonce(next), DOMAIN, (&mut body[..len]).into())
            .map_err(|_| Error::Payload)?;
        body[len..len + TAG].copy_from_slice(&tag);
        Ok(&buffer[..SEQUENCE + len + TAG])
    }

    /// Authenticate, check the counter and decode exactly one packet in place.
    /// Discard the entire buffer on error. No peer state changes on a forgery.
    pub fn open<'a>(&mut self, packet: &'a mut [u8]) -> Result<Frame<'a>, Error> {
        if !(SEQUENCE + HEADER_LEN + TAG..=MAX_PACKET_LEN).contains(&packet.len()) {
            return Err(Error::Length);
        }
        let (prefix, body) = packet.split_at_mut(SEQUENCE);
        let next = u64::from_be_bytes(prefix.try_into().map_err(|_| Error::Length)?);
        if next <= self.received {
            return Err(Error::Stale);
        }
        let (ciphertext, suffix) = body.split_at_mut(body.len() - TAG);
        let tag = Tag::try_from(&*suffix).map_err(|_| Error::Length)?;
        self.cipher
            .decrypt_inout_detached(
                &self.role.peer().nonce(next),
                DOMAIN,
                ciphertext.into(),
                &tag,
            )
            .map_err(|_| Error::Payload)?;
        self.received = next;
        Frame::decode(ciphertext)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::{Route, MAX_PAYLOAD_LEN};

    fn request() -> Frame<'static> {
        Frame::request(Route::new(1, 1, 1).unwrap(), 3, &[7; MAX_PAYLOAD_LEN]).unwrap()
    }

    #[test]
    fn only_the_other_role_opens_a_packet_once() {
        let mut a = Channel::new(Role::Device, &[1; 32]);
        let mut b = Channel::new(Role::Gateway, &[1; 32]);
        let mut wrong = Channel::new(Role::Gateway, &[2; 32]);
        let mut packet = [0; MAX_PACKET_LEN];
        let call = request();
        assert_eq!(a.seal(call, &mut packet).unwrap().len(), MAX_PACKET_LEN);
        let mut reflected = packet;
        assert!(a.open(&mut reflected).is_err());
        let mut copy = packet;
        assert!(wrong.open(&mut copy).is_err());
        for i in 0..packet.len() {
            let mut corrupt = packet;
            corrupt[i] ^= 1;
            assert!(b.open(&mut corrupt).is_err());
        }
        let mut replay = packet;
        let decoded = b.open(&mut packet).unwrap();
        assert_eq!(decoded, call);
        assert_eq!(b.open(&mut replay), Err(Error::Stale));
        let n = b
            .seal(decoded.reply(b"ok").unwrap(), &mut replay)
            .unwrap()
            .len();
        assert!(a.open(&mut replay[..n]).unwrap().is_response_to(call));
    }

    #[test]
    fn loss_is_allowed_and_sequences_never_wrap() {
        let mut a = Channel::new(Role::Gateway, &[3; 32]);
        let mut b = Channel::new(Role::Device, &[3; 32]);
        let mut late = [0; MAX_PACKET_LEN];
        let mut next = [0; MAX_PACKET_LEN];
        a.seal(request(), &mut late).unwrap();
        a.sent = u64::MAX - 1;
        a.seal(request(), &mut next).unwrap();
        assert_eq!(b.open(&mut next).unwrap(), request());
        assert_eq!(b.open(&mut late), Err(Error::Stale));
        assert_eq!(a.seal(request(), &mut next), Err(Error::Exhausted));
    }
}
