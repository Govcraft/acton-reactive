//! Portable RPC payloads carried inside [`crate::link::Frame`].
//!
//! Use this module to implement a gateway. Applications normally use the
//! typed client. Each transfer uses a fresh correlation. It sends one
//! request fragment at a time, then fetches any remaining reply fragments.
//! A fragment never authorizes dispatch by itself.

use super::Error;
use crate::link::MAX_PAYLOAD_LEN;

/// The discovery alias. Aliases 1 through 253 are available for actors.
/// Applications may reserve alias 254 for an independent channel.
pub const DIRECTORY: u8 = u8::MAX;
/// Maximum normalized agent URI size in bytes.
pub const MAX_URI: usize = 512;
/// One length byte, the operation name and the address.
pub const MAX_SELECTOR: usize = 1 + 128 + MAX_URI;
/// Bytes in a full fragment after its tag, offset, and total length.
pub const CHUNK: usize = MAX_PAYLOAD_LEN - 5;
/// A durable scope and an application sequence precede a queued request.
pub const RECEIPT_HEADER: usize = 16 + 8;

/// Validate a selector before looking up the canonical URI at the gateway.
pub fn validate(uri: &str, operation: &str) -> Result<(), Error> {
    if uri.len() > MAX_URI || operation.len() > 128 {
        return Err(Error::TooLarge);
    }
    if !uri.starts_with("agent://")
        || uri.contains(['?', '#'])
        || operation.is_empty()
        || !uri
            .bytes()
            .chain(operation.bytes())
            .all(|b| b.is_ascii_graphic())
    {
        return Err(Error::Invalid);
    }
    Ok(())
}

/// Write the exact URI and operation name, avoiding a hash collision or
/// dependence on the number assigned to the operation by the host.
pub fn selector(uri: &str, operation: &str, out: &mut [u8]) -> Result<usize, Error> {
    validate(uri, operation)?;
    let size = 1 + operation.len() + uri.len();
    let out = out.get_mut(..size).ok_or(Error::TooLarge)?;
    out[0] = u8::try_from(operation.len()).map_err(|_| Error::TooLarge)?;
    let (name, address) = out[1..].split_at_mut(operation.len());
    name.copy_from_slice(operation.as_bytes());
    address.copy_from_slice(uri.as_bytes());
    Ok(size)
}

/// Decode `(uri, operation)`. The gateway must match a registered,
/// canonical address before allowing access.
pub fn read_selector(bytes: &[u8]) -> Result<(&str, &str), Error> {
    let (&size, text) = bytes.split_first().ok_or(Error::Invalid)?;
    let (name, address) = text
        .split_at_checked(usize::from(size))
        .ok_or(Error::Invalid)?;
    let name = core::str::from_utf8(name).map_err(|_| Error::Invalid)?;
    let uri = core::str::from_utf8(address).map_err(|_| Error::Invalid)?;
    validate(uri, name)?;
    Ok((uri, name))
}

/// A validated fragment. All except the last are full. Empty input has
/// one empty fragment at offset zero.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub struct Fragment<'a> {
    offset: u16,
    total: u16,
    bytes: &'a [u8],
}

impl<'a> Fragment<'a> {
    /// Select a fragment starting at a multiple of [`CHUNK`].
    pub fn at(input: &'a [u8], offset: u16) -> Result<Self, Error> {
        let total = u16::try_from(input.len()).map_err(|_| Error::TooLarge)?;
        let n = size(offset, total)?;
        let start = usize::from(offset);
        Ok(Self {
            offset,
            total,
            bytes: &input[start..start + n],
        })
    }

    /// Index of the first byte of this piece.
    pub const fn offset(self) -> u16 {
        self.offset
    }

    /// Total logical message size.
    pub const fn total(self) -> u16 {
        self.total
    }

    /// Contents of this piece.
    pub const fn bytes(self) -> &'a [u8] {
        self.bytes
    }

    /// End of this fragment, also the offset of the next one when incomplete.
    pub fn end(self) -> u16 {
        self.offset + u16::try_from(self.bytes.len()).unwrap_or_default()
    }

    /// Whether all bytes have arrived if there are no earlier gaps.
    pub fn is_last(self) -> bool {
        self.end() == self.total
    }
}

fn size(offset: u16, total: u16) -> Result<usize, Error> {
    if !usize::from(offset).is_multiple_of(CHUNK)
        || offset > total
        || (offset == total && offset != 0)
    {
        return Err(Error::Invalid);
    }
    Ok(usize::from(total - offset).min(CHUNK))
}

/// A request or reply within one serial exchange.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Part<'a> {
    /// Resolve a selector without invoking the actor.
    Resolve(Fragment<'a>),
    /// Invoke a regular operation.
    Invoke(Fragment<'a>),
    /// Invoke a recoverable operation with a stable scope and sequence.
    Deliver(Fragment<'a>),
    /// Fetch the next part of a response.
    Fetch(u16),
    /// The receiver has this many bytes and is waiting for more.
    Continue(u16),
    /// Partial or complete response.
    Output(Fragment<'a>),
    /// Explicit failure. It is never an invitation to repeat the operation.
    Failed(Error),
    /// Only the directory may return this code, before any handler runs.
    Expired,
}

impl<'a> Part<'a> {
    /// Encode into an existing frame's application payload buffer.
    pub fn encode(self, output: &mut [u8; MAX_PAYLOAD_LEN]) -> &[u8] {
        let (tag, part) = match self {
            Self::Resolve(f) => (0xa1, f),
            Self::Invoke(f) => (0xa2, f),
            Self::Deliver(f) => (0xa3, f),
            Self::Fetch(position) | Self::Continue(position) => {
                output[0] = if matches!(self, Self::Fetch(_)) {
                    0xa4
                } else {
                    0xb1
                };
                output[1..3].copy_from_slice(&position.to_le_bytes());
                return &output[..3];
            }
            Self::Output(f) => (0xb2, f),
            Self::Failed(error) => {
                output[..2].copy_from_slice(&[0xb3, error.code()]);
                return &output[..2];
            }
            Self::Expired => {
                output[0] = 0xb4;
                return &output[..1];
            }
        };
        output[0] = tag;
        output[1..3].copy_from_slice(&part.offset.to_le_bytes());
        output[3..5].copy_from_slice(&part.total.to_le_bytes());
        let n = 5 + part.bytes.len();
        output[5..n].copy_from_slice(part.bytes);
        &output[..n]
    }

    /// Reject truncated, oversized, misaligned, or noncanonical pieces.
    pub fn decode(input: &'a [u8]) -> Result<Self, Error> {
        match *input {
            [0xa4, a, b] => Ok(Self::Fetch(u16::from_le_bytes([a, b]))),
            [0xb1, a, b] => Ok(Self::Continue(u16::from_le_bytes([a, b]))),
            [0xb3, code] => Error::from_code(code).map(Self::Failed),
            [0xb4] => Ok(Self::Expired),
            [tag, off_lo, off_hi, len_lo, len_hi, ref bytes @ ..] => {
                let offset = u16::from_le_bytes([off_lo, off_hi]);
                let total = u16::from_le_bytes([len_lo, len_hi]);
                if size(offset, total)? != bytes.len() {
                    return Err(Error::Invalid);
                }
                let f = Fragment {
                    offset,
                    total,
                    bytes,
                };
                match tag {
                    0xa1 => Ok(Self::Resolve(f)),
                    0xa2 => Ok(Self::Invoke(f)),
                    0xa3 => Ok(Self::Deliver(f)),
                    0xb2 => Ok(Self::Output(f)),
                    _ => Err(Error::Invalid),
                }
            }
            _ => Err(Error::Invalid),
        }
    }
}

impl Error {
    const fn code(self) -> u8 {
        match self {
            Self::Invalid => 1,
            Self::TooLarge => 2,
            Self::Unavailable => 3,
            Self::Denied => 4,
            Self::Busy => 5,
            Self::Timeout => 6,
            Self::Disconnected => 7,
            Self::Stale => 8,
            Self::Conflict => 9,
            Self::OutOfOrder => 10,
            Self::Exhausted => 11,
            Self::Uncertain => 12,
        }
    }

    const fn from_code(code: u8) -> Result<Self, Self> {
        match code {
            1 => Ok(Self::Invalid),
            2 => Ok(Self::TooLarge),
            3 => Ok(Self::Unavailable),
            4 => Ok(Self::Denied),
            5 => Ok(Self::Busy),
            6 => Ok(Self::Timeout),
            7 => Ok(Self::Disconnected),
            8 => Ok(Self::Stale),
            9 => Ok(Self::Conflict),
            10 => Ok(Self::OutOfOrder),
            11 => Ok(Self::Exhausted),
            12 => Ok(Self::Uncertain),
            _ => Err(Self::Invalid),
        }
    }
}

/// Read the durable identity and command from a complete delivery.
/// Match the scope against the one granted to the authenticated device.
pub fn read_delivery(bytes: &[u8]) -> Result<(crate::storage::Scope, u64, &[u8]), Error> {
    let (scope, rest) = bytes.split_first_chunk::<16>().ok_or(Error::Invalid)?;
    let (id, input) = rest.split_first_chunk::<8>().ok_or(Error::Invalid)?;
    let sequence = u64::from_le_bytes(*id);
    if sequence == 0 {
        return Err(Error::Invalid);
    }
    Ok((crate::storage::Scope::new(*scope), sequence, input))
}
