//! Portable storage for a single device, without a filesystem or allocator.
//!
//! A driver implementing [`Flash`] supplies a pair of independently erasable
//! banks per writer. [`RamFlash`] exercises the same interface in RAM.
//! Create a [`Journal`] for an opaque checkpoint or an [`Outbox`] for a
//! durable FIFO of requests. Resume it on boot. A commit writes the
//! inactive bank, synchronizes its data and checksum, and writes the commit
//! word before retiring the old bank. A reset during an update can expose
//! either complete state. On a failed write, reopen to determine which one.
//! Recovery can erase a superseded bank if a reset interrupted retirement.
//!
//! Call `create` only on a newly provisioned pair of erased banks. A reset
//! during provisioning can leave no committed image. In that case, `resume`
//! fails and the driver must explicitly erase both banks before another
//! `create`. Never automatically reinitialize a deployed device on a read
//! error. Reconcile its previous requests before assigning a fresh scope.
//!
//! The CRC-32C detects accidental corruption. Once an update succeeds,
//! damage to its image fails recovery instead of silently rolling back.
//! This assumes one fault at a time and a conforming driver. Reserve trusted
//! storage and protect it separately against tampering or rollback attacks.
//! Each update uses a bank erase. Size the flash for the expected write
//! rate or implement wear leveling in the driver.

mod flash;
mod image;
mod journal;
mod outbox;

pub use flash::{Bank, Flash, RamFlash, RamFlashError, WORD_SIZE};
pub use journal::Journal;
pub use outbox::{Outbox, OutboxStatus, Pending};

/// Stable, opaque binding provisioned with a storage partition.
///
/// For an outbox, bind the authenticated caller, logical destination and
/// command format. Preserve these bytes across reconnects and worker moves.
/// Use a fresh binding if an installation loses its sequence history. The
/// binding detects configuration mistakes. It provides no authentication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Scope([u8; 16]);

impl Scope {
    /// Attach a deployment-supplied binding.
    pub const fn new(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    /// The provisioned bytes, independent of the current network session.
    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

/// Storage failures. Reopen the partition after an I/O failure, even when
/// a driver might have completed the operation before returning its error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Error<E> {
    /// Driver error. A change may have reached flash.
    Flash(E),
    /// One bank cannot accommodate the configured maximum image.
    Capacity,
    /// Both banks are blank. Explicit initialization is required.
    Uninitialized,
    /// Initialization was attempted on nonblank media.
    Occupied,
    /// The provisioned binding does not match the one on disk.
    WrongScope,
    /// This is a different record kind or encoding version.
    WrongFormat,
    /// A committed record is invalid, or there is no recoverable image.
    Corrupt,
    /// The generations cannot be from consecutive commits.
    Ambiguous,
    /// A requested value exceeds its configured bound.
    TooLarge,
    /// All outbox entries are occupied. Consume and acknowledge the head.
    Full,
    /// A sequence is out of order, absent or already retired.
    Sequence,
    /// A sequence already has different command or reply bytes.
    Conflict,
    /// Acknowledgement requires a stored reply.
    NoReply,
    /// Incrementing a persistent counter would wrap it.
    Exhausted,
    /// An earlier write failed. Reopen the partition to learn its outcome.
    Poisoned,
}

impl<E: core::fmt::Display> core::fmt::Display for Error<E> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Flash(error) => return write!(f, "flash operation failed ({error})"),
            Self::Capacity => "invalid flash geometry or insufficient bank capacity",
            Self::Uninitialized => "storage has not been initialized",
            Self::Occupied => "initialization requires two erased banks",
            Self::WrongScope => "storage belongs to a different scope",
            Self::WrongFormat => "unexpected storage format or version",
            Self::Corrupt => "storage failed integrity checks",
            Self::Ambiguous => "storage generations are inconsistent",
            Self::TooLarge => "value exceeds the configured size",
            Self::Full => "device outbox is full",
            Self::Sequence => "unexpected outbox sequence",
            Self::Conflict => "outbox sequence reused with different bytes",
            Self::NoReply => "device outbox has no stored reply",
            Self::Exhausted => "persistent counter exhausted",
            Self::Poisoned => "an uncertain write requires recovery",
        })
    }
}

impl<E: core::error::Error + 'static> core::error::Error for Error<E> {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Flash(error) => Some(error),
            _ => None,
        }
    }
}
