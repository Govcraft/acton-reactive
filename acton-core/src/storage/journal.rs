use heapless::Vec;

use super::{
    image::{required, Image, Reader, Store, Writer},
    Error, Flash, Scope,
};

/// One bounded, replaceable device checkpoint.
///
/// `MAX` bounds the serialized state in bytes. Reserve two independent
/// banks using [`Self::required_bank_size`]. Each update writes the new
/// state to the other bank and commits it before retiring the previous one.
/// Keep this partition separate from any outbox. Callers own the state
/// encoding and must validate it after loading.
///
/// ```
/// use acton_core::storage::{Journal, RamFlash, Scope};
///
/// type Settings<'a> = Journal<&'a mut RamFlash<128>, 32>;
/// let scope = Scope::new(*b"threshold.v1....");
/// let mut flash = RamFlash::new();
/// {
///     let mut state = Settings::create(&mut flash, scope, &[20]).unwrap();
///     state.store(&[25]).unwrap();
/// }
/// let state = Settings::resume(&mut flash, scope).unwrap();
/// assert_eq!(state.load().unwrap(), &[25]);
/// ```
pub struct Journal<F, const MAX: usize>(Store<F, Vec<u8, MAX>>);

impl<F: Flash, const MAX: usize> Journal<F, MAX> {
    /// Minimum number of bytes per bank. `None` indicates an unencodable size.
    pub fn required_bank_size() -> Option<usize> {
        required::<Vec<u8, MAX>>()
    }

    /// Write an initial checkpoint. Fails unless both banks are entirely erased.
    pub fn create(flash: F, scope: Scope, initial: &[u8]) -> Result<Self, Error<F::Error>> {
        let value = Vec::from_slice(initial).map_err(|_| Error::TooLarge)?;
        Store::create(flash, scope, value).map(Self)
    }

    /// Recover the latest committed checkpoint and finish any interrupted retirement.
    pub fn resume(flash: F, scope: Scope) -> Result<Self, Error<F::Error>> {
        Store::resume(flash, scope).map(Self)
    }

    /// The binding verified at initialization.
    pub const fn scope(&self) -> Scope {
        self.0.scope()
    }

    /// Borrow committed state until the next store.
    pub fn load(&self) -> Result<&[u8], Error<F::Error>> {
        Ok(self.0.get()?.as_slice())
    }

    /// Persist a replacement. If an I/O failure interrupts a commit,
    /// [`Self::resume`] is required to discover which snapshot survived.
    pub fn store(&mut self, bytes: &[u8]) -> Result<(), Error<F::Error>> {
        self.0.get()?;
        let value = Vec::from_slice(bytes).map_err(|_| Error::TooLarge)?;
        self.0.change(|state| *state = value)
    }

    /// Return the driver, including after a failed write.
    pub fn into_flash(self) -> F {
        self.0.into_flash()
    }
}

impl<const MAX: usize> Image for Vec<u8, MAX> {
    const FORMAT: [u8; 8] = *b"ACTNSET1";

    fn max_bytes() -> Option<usize> {
        Some(MAX)
    }

    fn encode<F: Flash>(&self, output: &mut Writer<'_, F>) -> Result<(), Error<F::Error>> {
        output.put(self)
    }

    fn decode<F: Flash>(input: &mut Reader<'_, F>) -> Result<Self, Error<F::Error>> {
        let mut data = Self::new();
        data.resize_default(input.remaining())
            .map_err(|_| Error::Corrupt)?;
        input.take(&mut data)?;
        Ok(data)
    }
}
