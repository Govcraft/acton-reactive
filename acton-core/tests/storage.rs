use acton_core::storage::{Bank, Flash, RamFlash, RamFlashError, WORD_SIZE};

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
