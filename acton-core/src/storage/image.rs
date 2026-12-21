//! A single committed image in two alternating banks.
//!
//! Offset 0 is the commit word (generation and complement). Offset 16 is
//! a separate retirement word. A bank that has been superseded cannot be
//! mistaken for an active record if the latest image becomes unreadable.
//! Offset 32 holds the format, byte length and CRC-32C. The scope starts
//! at 48 and the encoded data at 64. Multibyte integers are little endian.

use super::{Bank, Error, Flash, Scope, WORD_SIZE};

type Word = [u8; WORD_SIZE];
const BLANK: Word = [0xff; WORD_SIZE];
const COMMIT: usize = 0;
const RETIRED: usize = WORD_SIZE;
const HEADER: usize = 2 * WORD_SIZE;
const SCOPE: usize = 3 * WORD_SIZE;
const DATA: usize = 4 * WORD_SIZE;

pub(super) trait Image: Sized {
    const FORMAT: [u8; 8];
    fn max_bytes() -> Option<usize>;
    fn encode<F: Flash>(&self, output: &mut Writer<'_, F>) -> Result<(), Error<F::Error>>;
    fn decode<F: Flash>(input: &mut Reader<'_, F>) -> Result<Self, Error<F::Error>>;
}

pub(super) fn required<T: Image>() -> Option<usize> {
    let len = T::max_bytes()?;
    u32::try_from(len).ok()?;
    DATA.checked_add(len)?.checked_next_multiple_of(WORD_SIZE)
}

pub(super) struct Store<F, T> {
    flash: F,
    scope: Scope,
    generation: Option<u64>,
    value: T,
}

impl<F: Flash, T: Image> Store<F, T> {
    pub(super) fn create(mut flash: F, scope: Scope, value: T) -> Result<Self, Error<F::Error>> {
        check_capacity::<_, T>(&flash)?;
        if !blank(&mut flash)? {
            return Err(Error::Occupied);
        }
        save(&mut flash, scope, 1, &value)?;
        Ok(Self {
            flash,
            scope,
            generation: Some(1),
            value,
        })
    }

    pub(super) fn resume(mut flash: F, scope: Scope) -> Result<Self, Error<F::Error>> {
        check_capacity::<_, T>(&flash)?;
        let (bank, generation, previous) = latest(&mut flash)?;
        let value = read_image(&mut flash, bank, generation, scope)?;
        // A reset between the commit and retirement barriers can leave
        // both copies live. Finish that commit before exposing its state.
        if let Some(previous) = previous {
            if word(&mut flash, previous, RETIRED)? == BLANK {
                // An interrupted erase or program can leave a word looking
                // blank. Avoid a second program on the same flash cells.
                erase(&mut flash, previous)?;
            }
        }
        Ok(Self {
            flash,
            scope,
            generation: Some(generation),
            value,
        })
    }

    pub(super) const fn scope(&self) -> Scope {
        self.scope
    }

    pub(super) fn into_flash(self) -> F {
        self.flash
    }

    pub(super) fn get(&self) -> Result<&T, Error<F::Error>> {
        self.generation.ok_or(Error::Poisoned)?;
        Ok(&self.value)
    }

    pub(super) fn remaining_writes(&self) -> Result<u64, Error<F::Error>> {
        Ok(u64::MAX - self.generation.ok_or(Error::Poisoned)?)
    }

    pub(super) fn change<R>(
        &mut self,
        update: impl FnOnce(&mut T) -> R,
    ) -> Result<R, Error<F::Error>> {
        let next = self
            .generation
            .ok_or(Error::Poisoned)?
            .checked_add(1)
            .ok_or(Error::Exhausted)?;
        // Mutate a single copy in place. A failed write leaves this
        // instance poisoned. Even reads must wait for explicit recovery.
        self.generation = None;
        let result = update(&mut self.value);
        save(&mut self.flash, self.scope, next, &self.value)?;
        self.generation = Some(next);
        Ok(result)
    }
}

fn check_capacity<F: Flash, T: Image>(flash: &F) -> Result<(), Error<F::Error>> {
    if !flash.bank_size().is_multiple_of(WORD_SIZE)
        || required::<T>().is_none_or(|n| n > flash.bank_size())
    {
        return Err(Error::Capacity);
    }
    Ok(())
}

fn word<F: Flash>(flash: &mut F, bank: Bank, offset: usize) -> Result<Word, Error<F::Error>> {
    let mut bytes = BLANK;
    flash.read(bank, offset, &mut bytes).map_err(Error::Flash)?;
    Ok(bytes)
}

fn blank<F: Flash>(flash: &mut F) -> Result<bool, Error<F::Error>> {
    for bank in [Bank::A, Bank::B] {
        for offset in (0..flash.bank_size()).step_by(WORD_SIZE) {
            if word(flash, bank, offset)? != BLANK {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

fn generation(marker: Word) -> Option<u64> {
    let mut number = [0; 8];
    number.copy_from_slice(&marker[..8]);
    let n = u64::from_le_bytes(number);
    // Every bit and its inverse must be present. A partial program or
    // erase can invalidate a marker but cannot produce another number.
    (n != 0 && marker[8..] == (!n).to_le_bytes()).then_some(n)
}

fn latest<F: Flash>(flash: &mut F) -> Result<(Bank, u64, Option<Bank>), Error<F::Error>> {
    let a = generation(word(flash, Bank::A, COMMIT)?);
    let b = generation(word(flash, Bank::B, COMMIT)?);
    if a.is_some_and(|n| n % 2 == 0) || b.is_some_and(|n| n % 2 == 1) {
        return Err(Error::Ambiguous);
    }
    let state = match (a, b) {
        (Some(x), Some(y)) if x.abs_diff(y) != 1 => return Err(Error::Ambiguous),
        (Some(x), Some(y)) if x > y => (Bank::A, x, Some(Bank::B)),
        (Some(_), Some(y)) => (Bank::B, y, Some(Bank::A)),
        (Some(x), None) => (Bank::A, x, None),
        (None, Some(y)) => (Bank::B, y, None),
        (None, None) if blank(flash)? => return Err(Error::Uninitialized),
        (None, None) => return Err(Error::Corrupt),
    };
    if word(flash, state.0, RETIRED)? != BLANK {
        return Err(Error::Corrupt);
    }
    Ok(state)
}

fn erase<F: Flash>(flash: &mut F, bank: Bank) -> Result<(), Error<F::Error>> {
    flash.erase(bank).map_err(Error::Flash)?;
    flash.sync().map_err(Error::Flash)
}

fn retire<F: Flash>(flash: &mut F, bank: Bank) -> Result<(), Error<F::Error>> {
    flash
        .program(bank, RETIRED, &[0; WORD_SIZE])
        .map_err(Error::Flash)?;
    flash.sync().map_err(Error::Flash)
}

pub(super) fn save<F: Flash, T: Image>(
    flash: &mut F,
    scope: Scope,
    generation: u64,
    value: &T,
) -> Result<(), Error<F::Error>> {
    let (bank, old) = if generation % 2 == 1 {
        (Bank::A, Bank::B)
    } else {
        (Bank::B, Bank::A)
    };
    // Even during first provisioning, a failed prior attempt may have
    // left an apparently blank word that is unsafe to program again.
    erase(flash, bank)?;
    let mut output = Writer {
        flash,
        bank,
        buffer: BLANK,
        written: 0,
        checksum: Checksum::new(generation, scope, T::FORMAT),
    };
    value.encode(&mut output)?;
    if !output.written.is_multiple_of(WORD_SIZE) {
        output.flush_word()?;
    }
    let size = u32::try_from(output.written)
        .map_err(|_| Error::Capacity)?
        .to_le_bytes();
    let mut metadata = [0; WORD_SIZE];
    metadata[..8].copy_from_slice(&T::FORMAT);
    metadata[8..12].copy_from_slice(&size);
    metadata[12..].copy_from_slice(&output.checksum.finish(size));
    flash
        .program(bank, HEADER, &metadata)
        .map_err(Error::Flash)?;
    flash
        .program(bank, SCOPE, scope.as_bytes())
        .map_err(Error::Flash)?;
    flash.sync().map_err(Error::Flash)?;

    let mut marker = [0; WORD_SIZE];
    marker[..8].copy_from_slice(&generation.to_le_bytes());
    marker[8..].copy_from_slice(&(!generation).to_le_bytes());
    flash.program(bank, COMMIT, &marker).map_err(Error::Flash)?;
    flash.sync().map_err(Error::Flash)?;
    if generation > 1 {
        retire(flash, old)?;
    }
    Ok(())
}

fn read_image<F: Flash, T: Image>(
    flash: &mut F,
    bank: Bank,
    generation: u64,
    scope: Scope,
) -> Result<T, Error<F::Error>> {
    let metadata = word(flash, bank, HEADER)?;
    if metadata[..8] != T::FORMAT {
        return Err(Error::WrongFormat);
    }
    if word(flash, bank, SCOPE)? != *scope.as_bytes() {
        return Err(Error::WrongScope);
    }
    let mut encoded_size = [0; 4];
    encoded_size.copy_from_slice(&metadata[8..12]);
    let size = usize::try_from(u32::from_le_bytes(encoded_size)).map_err(|_| Error::Corrupt)?;
    if T::max_bytes().is_none_or(|max| size > max) {
        return Err(Error::Corrupt);
    }
    let mut input = Reader {
        flash,
        bank,
        buffer: BLANK,
        consumed: 0,
        remaining: size,
        checksum: Checksum::new(generation, scope, T::FORMAT),
    };
    let value = T::decode(&mut input)?;
    if input.remaining != 0 || input.checksum.finish(encoded_size) != metadata[12..] {
        return Err(Error::Corrupt);
    }
    Ok(value)
}

/// Stream the image directly from the caller's bounded state.
pub(super) struct Writer<'a, F> {
    flash: &'a mut F,
    bank: Bank,
    buffer: Word,
    written: usize,
    checksum: Checksum,
}

impl<F: Flash> Writer<'_, F> {
    pub(super) fn put(&mut self, mut bytes: &[u8]) -> Result<(), Error<F::Error>> {
        self.checksum.add(bytes);
        while !bytes.is_empty() {
            let space = &mut self.buffer[self.written % WORD_SIZE..];
            let count = space.len().min(bytes.len());
            space[..count].copy_from_slice(&bytes[..count]);
            self.written += count;
            bytes = &bytes[count..];
            if self.written.is_multiple_of(WORD_SIZE) {
                self.flush_word()?;
            }
        }
        Ok(())
    }

    fn flush_word(&mut self) -> Result<(), Error<F::Error>> {
        let offset = DATA + (self.written - 1) / WORD_SIZE * WORD_SIZE;
        self.flash
            .program(self.bank, offset, &self.buffer)
            .map_err(Error::Flash)?;
        self.buffer = BLANK;
        Ok(())
    }
}

pub(super) struct Reader<'a, F> {
    flash: &'a mut F,
    bank: Bank,
    buffer: Word,
    consumed: usize,
    remaining: usize,
    checksum: Checksum,
}

impl<F: Flash> Reader<'_, F> {
    pub(super) const fn remaining(&self) -> usize {
        self.remaining
    }

    pub(super) fn take(&mut self, out: &mut [u8]) -> Result<(), Error<F::Error>> {
        self.remaining = self
            .remaining
            .checked_sub(out.len())
            .ok_or(Error::Corrupt)?;
        let mut bytes = &mut *out;
        while !bytes.is_empty() {
            if self.consumed.is_multiple_of(WORD_SIZE) {
                self.buffer = word(self.flash, self.bank, DATA + self.consumed)?;
            }
            let available = &self.buffer[self.consumed % WORD_SIZE..];
            let count = available.len().min(bytes.len());
            bytes[..count].copy_from_slice(&available[..count]);
            self.consumed += count;
            bytes = &mut bytes[count..];
        }
        self.checksum.add(out);
        Ok(())
    }
}

// CRC-32C (Castagnoli), reflected. Detects accidental media damage.
// Authentication belongs to the device's protected transport or storage.
struct Checksum(u32);

impl Checksum {
    fn new(generation: u64, scope: Scope, kind: [u8; 8]) -> Self {
        let mut sum = Self(u32::MAX);
        sum.add(&generation.to_le_bytes());
        sum.add(scope.as_bytes());
        sum.add(&kind);
        sum
    }

    fn add(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 ^= u32::from(byte);
            for _ in 0..8 {
                self.0 = if self.0 & 1 == 0 {
                    self.0 >> 1
                } else {
                    (self.0 >> 1) ^ 0x82f6_3b78
                };
            }
        }
    }

    fn finish(mut self, size: [u8; 4]) -> [u8; 4] {
        self.add(&size);
        (!self.0).to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use heapless::Vec;

    use super::{save, Checksum};
    use crate::storage::{Error, Journal, RamFlash, Scope};

    #[test]
    fn generation_never_wraps_or_discards_the_last_checkpoint() {
        let mut flash = RamFlash::<80>::new();
        let scope = Scope::new([17; 16]);
        let value = Vec::<u8, 16>::from_slice(b"before").unwrap();
        save(&mut flash, scope, u64::MAX - 1, &value).unwrap();
        let mut state = Journal::<_, 16>::resume(&mut flash, scope).unwrap();
        state.store(b"last").unwrap();
        assert_eq!(state.store(b"lost"), Err(Error::Exhausted));
        assert_eq!(state.load().unwrap(), b"last");
        let state = Journal::<_, 16>::resume(&mut flash, scope).unwrap();
        assert_eq!(state.load().unwrap(), b"last");
    }

    #[test]
    fn crc32c_check_value() {
        let mut crc = Checksum(u32::MAX);
        crc.add(b"12345");
        assert_eq!(u32::from_le_bytes(crc.finish(*b"6789")), 0xe306_9283);
    }
}
