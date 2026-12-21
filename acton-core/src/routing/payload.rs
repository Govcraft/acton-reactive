use super::Error;
use crate::Request;

/// Encode a single typed value into bounded storage.
///
/// Return the number of initialized bytes, or [`Error::TooLarge`] when the
/// value cannot fit. A decoder must consume and validate the entire input.
/// The built-in integer codecs use little-endian byte order.
pub trait Payload: Sized {
    /// Encode this value.
    fn encode(&self, output: &mut [u8]) -> Result<usize, Error>;
    /// Read exactly one value.
    fn decode(input: &[u8]) -> Result<Self, Error>;
}

/// A typed request that can be routed through a device gateway.
///
/// Use the same versioned operation name and payload codecs at both ends.
/// For an admission receipt, use `()` as the response type.
pub trait Rpc: Request<Response: Payload> + Payload {
    /// An explicit wire identifier of 1 to 128 printable non-space ASCII bytes.
    const NAME: &'static str;
}

impl<const N: usize> Payload for [u8; N] {
    fn encode(&self, output: &mut [u8]) -> Result<usize, Error> {
        output
            .get_mut(..N)
            .ok_or(Error::TooLarge)?
            .copy_from_slice(self);
        Ok(N)
    }

    fn decode(input: &[u8]) -> Result<Self, Error> {
        input.try_into().map_err(|_| Error::Invalid)
    }
}

impl Payload for () {
    fn encode(&self, _: &mut [u8]) -> Result<usize, Error> {
        Ok(0)
    }

    fn decode(input: &[u8]) -> Result<Self, Error> {
        if input.is_empty() {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
}

impl Payload for bool {
    fn encode(&self, output: &mut [u8]) -> Result<usize, Error> {
        u8::from(*self).encode(output)
    }

    fn decode(input: &[u8]) -> Result<Self, Error> {
        match input {
            [0] => Ok(false),
            [1] => Ok(true),
            _ => Err(Error::Invalid),
        }
    }
}

macro_rules! integer {
    ($($ty:ty),+) => {
        $(impl Payload for $ty {
            fn encode(&self, output: &mut [u8]) -> Result<usize, Error> {
                self.to_le_bytes().encode(output)
            }
            fn decode(input: &[u8]) -> Result<Self, Error> {
                Ok(Self::from_le_bytes(Payload::decode(input)?))
            }
        })+
    }
}
integer!(u8, u16, u32, u64, u128, i8, i16, i32, i64, i128);
