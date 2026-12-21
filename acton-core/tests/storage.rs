use acton_core::storage::{Bank, Error, Flash, Journal, RamFlash, RamFlashError, Scope, WORD_SIZE};

#[test]
fn flash_enforces_alignment_and_erases_only_the_requested_bank() {
    let mut flash = RamFlash::<64>::new();
    let word = [0x77; WORD_SIZE];
    let mut buffer = [0; WORD_SIZE];
    for bank in [Bank::A, Bank::B] {
        flash.program(bank, WORD_SIZE, &word).unwrap();
        assert_eq!(
            flash.program(bank, WORD_SIZE, &word),
            Err(RamFlashError::NeedsErase)
        );
    }
    flash.erase(Bank::A).unwrap();
    flash.sync().unwrap();
    flash.read(Bank::A, WORD_SIZE, &mut buffer).unwrap();
    assert_eq!(buffer, [0xff; WORD_SIZE]);
    flash.read(Bank::B, WORD_SIZE, &mut buffer).unwrap();
    assert_eq!(buffer, word);
    assert_eq!(
        flash.read(Bank::B, 64, &mut buffer),
        Err(RamFlashError::Bounds)
    );
    assert_eq!(
        flash.program(Bank::A, 4, &word),
        Err(RamFlashError::Alignment)
    );
    assert_eq!(
        flash.program(Bank::A, 0, &[0]),
        Err(RamFlashError::Alignment)
    );
}

const SCOPE: Scope = Scope::new(*b"thermostat-v0001");

#[test]
fn create_and_resume_are_distinct_and_never_reset_a_live_partition() {
    type State<'a> = Journal<&'a mut RamFlash<96>, 32>;
    let mut media = RamFlash::<96>::new();
    assert_eq!(State::required_bank_size(), Some(96));
    assert!(matches!(
        State::resume(&mut media, SCOPE),
        Err(Error::Uninitialized)
    ));
    let mut state = State::create(&mut media, SCOPE, b"first").unwrap();
    assert_eq!(state.scope(), SCOPE);
    assert_eq!(state.store(&[0; 33]), Err(Error::TooLarge));
    assert_eq!(state.load().unwrap(), b"first");
    state.store(&[9; 32]).unwrap();
    assert!(matches!(
        State::create(&mut media, SCOPE, b"replacement"),
        Err(Error::Occupied)
    ));
    assert!(matches!(
        State::resume(&mut media, Scope::new([3; 16])),
        Err(Error::WrongScope)
    ));
    let mut restored = State::resume(&mut media, SCOPE).unwrap();
    assert_eq!(restored.load().unwrap(), &[9; 32]);
    restored.store(&[]).unwrap();
    let empty = State::resume(&mut media, SCOPE).unwrap();
    assert_eq!(empty.load().unwrap(), b"");
}

#[test]
fn each_bank_must_fit_the_entire_largest_image() {
    assert!(matches!(
        Journal::<_, 33>::create(RamFlash::<96>::new(), SCOPE, &[]),
        Err(Error::Capacity)
    ));
    assert!(matches!(
        Journal::<_, 1>::create(RamFlash::<85>::new(), SCOPE, &[]),
        Err(Error::Capacity)
    ));
    assert!(matches!(
        Journal::<_, 3>::create(RamFlash::<80>::new(), SCOPE, b"four"),
        Err(Error::TooLarge)
    ));
    let mut state = Journal::<_, 33>::create(RamFlash::<112>::new(), SCOPE, b"one").unwrap();
    for size in 0..=33 {
        let bytes = &[123; 33][..size];
        state.store(bytes).unwrap();
        state = Journal::resume(state.into_flash(), SCOPE).unwrap();
        assert_eq!(state.load().unwrap(), bytes);
    }
}
