use core::fmt;

/// Size of each aligned read and program operation, in bytes.
pub const WORD_SIZE: usize = 16;

/// One of two independently erasable regions reserved for a single writer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Bank {
    /// First region.
    A,
    /// Second region.
    B,
}

impl Bank {
    /// Index in a pair of bank descriptors.
    pub const fn index(self) -> usize {
        match self {
            Self::A => 0,
            Self::B => 1,
        }
    }
}

/// Exclusive access to two equal flash banks. A bank may span erase sectors.
///
/// The journal uses only `WORD_SIZE`-byte reads and programs at multiples of
/// `WORD_SIZE`. The driver may split them further. Programs change ones to
/// zeros in an erased word. Each word is programmed at most once per erase.
/// On power loss, an interrupted program or erase may leave *any* subset of
/// the requested bit transitions. It must leave the other words or bank
/// untouched. After a successful `sync` all preceding operations must have
/// reached nonvolatile storage, in the same order as the completed barriers.
///
/// Reserve the pair for one journal or one outbox. Never share the same
/// partition with another writer. A driver with a cache must discard any
/// uncommitted writes when recovering from a fault. Use a worker outside
/// time-critical handlers if flash operations can block the scheduler.
pub trait Flash {
    /// Device-specific I/O error.
    type Error;

    /// Size of each bank in bytes, a multiple of `WORD_SIZE`.
    fn bank_size(&self) -> usize;

    /// Read the bytes at the given bank-relative offset.
    fn read(&mut self, bank: Bank, offset: usize, output: &mut [u8]) -> Result<(), Self::Error>;

    /// Erase one complete bank to `0xff`, preserving the other bank.
    fn erase(&mut self, bank: Bank) -> Result<(), Self::Error>;

    /// Program bytes at the given bank-relative offset.
    fn program(&mut self, bank: Bank, offset: usize, data: &[u8]) -> Result<(), Self::Error>;

    /// Wait for all outstanding writes and erases to be durable.
    fn sync(&mut self) -> Result<(), Self::Error>;
}

impl<F: Flash + ?Sized> Flash for &mut F {
    type Error = F::Error;

    fn bank_size(&self) -> usize {
        (**self).bank_size()
    }

    fn read(&mut self, bank: Bank, offset: usize, output: &mut [u8]) -> Result<(), Self::Error> {
        (**self).read(bank, offset, output)
    }

    fn erase(&mut self, bank: Bank) -> Result<(), Self::Error> {
        (**self).erase(bank)
    }

    fn program(&mut self, bank: Bank, offset: usize, data: &[u8]) -> Result<(), Self::Error> {
        (**self).program(bank, offset, data)
    }

    fn sync(&mut self) -> Result<(), Self::Error> {
        (**self).sync()
    }
}

/// Simulated flash for examples and host tests. The bytes live in RAM and
/// survive dropping a journal if the application retains this value.
#[derive(Clone)]
pub struct RamFlash<const BANK_BYTES: usize> {
    banks: [[u8; BANK_BYTES]; 2],
}

impl<const BANK_BYTES: usize> RamFlash<BANK_BYTES> {
    /// Create two erased banks.
    pub const fn new() -> Self {
        Self {
            banks: [[0xff; BANK_BYTES]; 2],
        }
    }

    fn word(&mut self, bank: Bank, offset: usize, len: usize) -> Result<&mut [u8], RamFlashError> {
        if !offset.is_multiple_of(WORD_SIZE) || len != WORD_SIZE {
            return Err(RamFlashError::Alignment);
        }
        self.banks[bank.index()]
            .get_mut(offset..offset.saturating_add(len))
            .ok_or(RamFlashError::Bounds)
    }
}

impl<const BANK_BYTES: usize> Default for RamFlash<BANK_BYTES> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const BANK_BYTES: usize> Flash for RamFlash<BANK_BYTES> {
    type Error = RamFlashError;

    fn bank_size(&self) -> usize {
        BANK_BYTES
    }

    fn read(&mut self, bank: Bank, offset: usize, output: &mut [u8]) -> Result<(), Self::Error> {
        output.copy_from_slice(self.word(bank, offset, output.len())?);
        Ok(())
    }

    fn erase(&mut self, bank: Bank) -> Result<(), Self::Error> {
        self.banks[bank.index()].fill(0xff);
        Ok(())
    }

    fn program(&mut self, bank: Bank, offset: usize, data: &[u8]) -> Result<(), Self::Error> {
        let target = self.word(bank, offset, data.len())?;
        if target.iter().any(|&byte| byte != 0xff) {
            return Err(RamFlashError::NeedsErase);
        }
        target.copy_from_slice(data);
        Ok(())
    }

    fn sync(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// An invalid simulated flash operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RamFlashError {
    /// Offset or size violates the word-aligned access contract.
    Alignment,
    /// Operation extends beyond the bank.
    Bounds,
    /// Program would overwrite an unerased word.
    NeedsErase,
}

impl fmt::Display for RamFlashError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Alignment => "unaligned flash operation",
            Self::Bounds => "operation outside flash bank",
            Self::NeedsErase => "flash word must be erased before programming",
        })
    }
}

impl core::error::Error for RamFlashError {}
