//! Portable storage for a single device, without a filesystem or allocator.
//!
//! A driver implementing [`Flash`] supplies a pair of independently erasable
//! banks per writer. [`RamFlash`] exercises the same interface in RAM.

mod flash;

pub use flash::{Bank, Flash, RamFlash, RamFlashError, WORD_SIZE};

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
