//! The board and the gateway run the same side-effect-free check. The sample
//! sequence lets the test correlate a host execution with the persisted row.

use acton_core::{
    Request,
    routing::{Error, Payload, Rpc},
};

pub const THERMOSTAT: &str = "agent://lab.example/greenhouse/check_01h455vb4pex5vsknk084sn02q";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Check {
    pub sequence: u32,
    pub degrees: u8,
    pub limit: u8,
}

impl Check {
    pub const fn alarm(self) -> bool {
        self.degrees >= self.limit
    }
}

impl Request for Check {
    type Response = bool;
}

impl Rpc for Check {
    const NAME: &'static str = "monitor.threshold.v1";
}

impl Payload for Check {
    fn encode(&self, output: &mut [u8]) -> Result<usize, Error> {
        let [a, b, c, d] = self.sequence.to_be_bytes();
        [a, b, c, d, self.degrees, self.limit].encode(output)
    }

    fn decode(input: &[u8]) -> Result<Self, Error> {
        let [a, b, c, d, degrees, limit @ 1..=100] = *input else {
            return Err(Error::Invalid);
        };
        let sequence = u32::from_be_bytes([a, b, c, d]);
        if sequence == 0 {
            return Err(Error::Invalid);
        }
        Ok(Self {
            sequence,
            degrees,
            limit,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn threshold_is_inclusive_and_the_codec_rejects_invalid_readings() {
        let check = Check {
            sequence: 0x0102_0304,
            degrees: 28,
            limit: 28,
        };
        assert!(check.alarm());
        assert!(
            !Check {
                degrees: 27,
                ..check
            }
            .alarm()
        );
        let mut buf = [0; 7];
        assert_eq!(check.encode(&mut buf[..5]), Err(Error::TooLarge));
        assert_eq!(check.encode(&mut buf), Ok(6));
        assert_eq!(&buf[..6], [1, 2, 3, 4, 28, 28]);
        assert_eq!(Check::decode(&buf[..6]), Ok(check));
        assert_eq!(Check::decode(&buf), Err(Error::Invalid));
        assert_eq!(Check::decode(&buf[..5]), Err(Error::Invalid));
        for invalid in [
            [0, 0, 0, 0, 29, 28],
            [0, 0, 0, 1, 29, 0],
            [0, 0, 0, 1, 29, 101],
        ] {
            assert_eq!(Check::decode(&invalid), Err(Error::Invalid));
        }
    }
}
