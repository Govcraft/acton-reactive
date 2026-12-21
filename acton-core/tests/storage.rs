use acton_core::storage::{
    Bank, Error, Flash, Journal, Outbox, OutboxStatus, Pending, RamFlash, RamFlashError, Scope,
    WORD_SIZE,
};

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

type Queue = Outbox<RamFlash<160>, 2, 24>;

#[test]
fn a_full_outbox_keeps_room_for_the_reply_through_every_restart() {
    assert_eq!(Queue::required_bank_size(), Some(160));
    assert_eq!(Outbox::<RamFlash<80>, 0, 4>::required_bank_size(), None);
    assert!(matches!(
        Outbox::<_, 2, 24>::create(RamFlash::<144>::new(), SCOPE),
        Err(Error::Capacity)
    ));
    let mut queue = Queue::create(RamFlash::new(), SCOPE).unwrap();
    assert_eq!(queue.scope(), SCOPE);
    assert_eq!(queue.front(), Ok(None));
    assert_eq!(queue.enqueue(&[0; 25]), Err(Error::TooLarge));
    assert_eq!(queue.enqueue(&[1; 24]), Ok(1));
    assert_eq!(queue.enqueue(&[2; 24]), Ok(2));
    assert_eq!(queue.enqueue(&[3; 24]), Err(Error::Full));

    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    assert_eq!(
        queue.front(),
        Ok(Some(Pending {
            sequence: 1,
            command: &[1; 24],
            reply: None,
        }))
    );
    assert_eq!(queue.acknowledge(1), Err(Error::NoReply));
    assert_eq!(queue.record_reply(1, &[9; 25]), Err(Error::TooLarge));
    queue.record_reply(1, &[9; 24]).unwrap();

    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    assert_eq!(
        queue.status(),
        Ok(OutboxStatus {
            acknowledged: 0,
            pending: 2,
            ready: true,
        })
    );
    assert_eq!(
        queue.front(),
        Ok(Some(Pending {
            sequence: 1,
            command: &[1; 24],
            reply: Some(&[9; 24]),
        }))
    );
    assert_eq!(queue.enqueue(b"three"), Err(Error::Full));
    queue.acknowledge(1).unwrap();

    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    assert_eq!(
        queue.status(),
        Ok(OutboxStatus {
            acknowledged: 1,
            pending: 1,
            ready: false,
        })
    );
    assert_eq!(
        queue.front(),
        Ok(Some(Pending {
            sequence: 2,
            command: &[2; 24],
            reply: None,
        }))
    );
    queue.record_reply(2, &[]).unwrap();
    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    assert_eq!(queue.front().unwrap().unwrap().reply, Some([].as_slice()));
    queue.acknowledge(2).unwrap();

    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    assert_eq!(queue.front(), Ok(None));
    assert_eq!(queue.enqueue(&[]), Ok(3));
    let queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    assert_eq!(queue.front().unwrap().unwrap().command, b"");
}

#[test]
fn replay_accepts_only_identical_commands_and_replies_for_their_original_sequence() {
    let mut queue = Queue::create(RamFlash::new(), SCOPE).unwrap();
    assert_eq!(queue.enqueue_at(0, b"zero"), Err(Error::Sequence));
    assert_eq!(queue.acknowledge(0), Err(Error::Sequence));
    assert_eq!(queue.enqueue_at(2, b"gap"), Err(Error::Sequence));
    queue.enqueue_at(1, b"first").unwrap();
    queue.enqueue_at(2, b"second").unwrap();
    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    queue.enqueue_at(1, b"first").unwrap();
    queue.enqueue_at(2, b"second").unwrap();
    assert_eq!(queue.enqueue_at(2, b"changed"), Err(Error::Conflict));
    assert_eq!(queue.record_reply(2, b"early"), Err(Error::Sequence));
    assert_eq!(queue.acknowledge(2), Err(Error::Sequence));
    queue.record_reply(1, b"done").unwrap();
    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    queue.record_reply(1, b"done").unwrap();
    assert_eq!(queue.record_reply(1, b"other"), Err(Error::Conflict));
    queue.acknowledge(1).unwrap();
    let mut queue = Queue::resume(queue.into_flash(), SCOPE).unwrap();
    queue.acknowledge(1).unwrap();
    assert_eq!(queue.enqueue_at(1, b"first"), Err(Error::Sequence));
    assert_eq!(queue.record_reply(1, b"late"), Err(Error::Sequence));
    assert_eq!(queue.front().unwrap().unwrap().command, b"second");
}

#[test]
fn a_queue_cannot_resume_a_checkpoint_or_another_delivery_stream() {
    let mut media = RamFlash::<160>::new();
    Outbox::<_, 2, 24>::create(&mut media, SCOPE).unwrap();
    assert!(matches!(
        Journal::<_, 8>::resume(&mut media, SCOPE),
        Err(Error::WrongFormat)
    ));
    assert!(matches!(
        Queue::resume(media, Scope::new(*b"thermostat-v0002")),
        Err(Error::WrongScope)
    ));
    let journal = Journal::<_, 8>::create(RamFlash::new(), SCOPE, b"sample").unwrap();
    assert!(matches!(
        Queue::resume(journal.into_flash(), SCOPE),
        Err(Error::WrongFormat)
    ));
}

// A driver can make a change durable before reporting success, lose the
// current batch on a failed barrier, or stop partway through an erase/program.
const BANK_BYTES: usize = 160;
type Banks = [[u8; BANK_BYTES]; 2];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PowerLoss;

#[derive(Debug, Clone, Copy)]
enum Cut {
    Prefix(usize),
    Suffix(usize),
    LoseBatch,
}

struct TestFlash {
    banks: Banks,
    synced: Banks,
    operations: Vec<usize>,
    fault: Option<(usize, Cut)>,
}

impl TestFlash {
    const fn boot(banks: &Banks) -> Self {
        Self {
            banks: *banks,
            synced: *banks,
            operations: Vec::new(),
            fault: None,
        }
    }

    fn step(&mut self, bits: usize) -> Result<(), Cut> {
        let index = self.operations.len();
        self.operations.push(bits);
        if let Some((target, cut)) = self.fault {
            if target == index {
                if matches!(cut, Cut::LoseBatch) {
                    self.banks = self.synced;
                }
                return Err(cut);
            }
        }
        Ok(())
    }

    fn write(&mut self, bank: Bank, offset: usize, data: &[u8]) -> Result<(), PowerLoss> {
        let bits = data.len() * 8;
        let result = self.step(bits);
        let target = &mut self.banks[bank.index()][offset..offset + data.len()];
        let torn = match result {
            Ok(()) => {
                target.copy_from_slice(data);
                return Ok(());
            }
            Err(Cut::LoseBatch) => return Err(PowerLoss),
            Err(Cut::Prefix(n)) => 0..n,
            Err(Cut::Suffix(n)) => (bits - n)..bits,
        };
        for bit in torn {
            let byte = &mut target[bit / 8];
            *byte ^= (*byte ^ data[bit / 8]) & (1 << (bit % 8));
        }
        Err(PowerLoss)
    }
}

impl Flash for TestFlash {
    type Error = PowerLoss;

    fn bank_size(&self) -> usize {
        BANK_BYTES
    }

    fn read(&mut self, bank: Bank, offset: usize, out: &mut [u8]) -> Result<(), Self::Error> {
        self.step(0).map_err(|_| PowerLoss)?;
        assert!(offset.is_multiple_of(WORD_SIZE));
        assert_eq!(out.len(), WORD_SIZE);
        out.copy_from_slice(&self.banks[bank.index()][offset..offset + WORD_SIZE]);
        Ok(())
    }

    fn erase(&mut self, bank: Bank) -> Result<(), Self::Error> {
        self.write(bank, 0, &[0xff; BANK_BYTES])
    }

    fn program(&mut self, bank: Bank, offset: usize, data: &[u8]) -> Result<(), Self::Error> {
        assert!(offset.is_multiple_of(WORD_SIZE));
        assert_eq!(data.len(), WORD_SIZE);
        assert_eq!(
            self.banks[bank.index()][offset..offset + WORD_SIZE],
            [0xff; WORD_SIZE]
        );
        self.write(bank, offset, data)
    }

    fn sync(&mut self) -> Result<(), Self::Error> {
        self.step(0).map_err(|_| PowerLoss)?;
        self.synced = self.banks;
        Ok(())
    }
}

// Measure the successful operation trace. Repeat it with a power failure
// at every driver call, including every possible cut bit in either direction.
fn interrupt_every_step(
    banks: &Banks,
    run: impl Fn(&mut TestFlash) -> Result<(), Error<PowerLoss>>,
    recover: impl Fn(&mut TestFlash),
) -> Banks {
    let mut baseline = TestFlash::boot(banks);
    run(&mut baseline).unwrap();
    assert_eq!(baseline.banks, baseline.synced);
    assert_ne!(baseline.operations.len(), 0);
    for (step, bits) in baseline.operations.into_iter().enumerate() {
        let cuts = (0..=bits).flat_map(|n| [Cut::Prefix(n), Cut::Suffix(n)]);
        for cut in cuts.chain([Cut::LoseBatch]) {
            let mut flash = TestFlash::boot(banks);
            flash.fault = Some((step, cut));
            assert_eq!(
                run(&mut flash),
                Err(Error::Flash(PowerLoss)),
                "step {step} {cut:?}"
            );
            recover(&mut TestFlash::boot(&flash.banks));
        }
    }
    baseline.banks
}

const EMPTY: Banks = [[0xff; BANK_BYTES]; 2];
type State<'a> = Journal<&'a mut TestFlash, 32>;

#[test]
fn interrupted_provisioning_never_exposes_an_uncommitted_value() {
    interrupt_every_step(
        &EMPTY,
        |flash| State::create(flash, SCOPE, b"initial").map(drop),
        |flash| match State::resume(flash, SCOPE) {
            Ok(state) => assert_eq!(state.load().unwrap(), b"initial"),
            Err(Error::Uninitialized) => assert_eq!(flash.banks, EMPTY),
            Err(Error::Corrupt) => {
                assert_ne!(flash.banks, EMPTY);
                assert!(matches!(
                    State::create(flash, SCOPE, b"replacement"),
                    Err(Error::Occupied)
                ));
            }
            Err(error) => panic!("unexpected error {error:?}"),
        },
    );
}

#[test]
fn interrupted_checkpoint_returns_one_complete_state_and_allows_progress() {
    let mut flash = TestFlash::boot(&EMPTY);
    let mut state = State::create(&mut flash, SCOPE, b"first").unwrap();
    state.store(b"second").unwrap();
    interrupt_every_step(
        &flash.banks,
        |flash| {
            let mut state = State::resume(flash, SCOPE)?;
            let result = state.store(&[22; 31]);
            if result.is_err() {
                assert_eq!(state.load(), Err(Error::Poisoned));
                assert_eq!(state.store(b"more"), Err(Error::Poisoned));
            }
            result
        },
        |flash| {
            let mut state = State::resume(flash, SCOPE).unwrap();
            let bytes = state.load().unwrap();
            assert!(bytes == b"second" || bytes == [22; 31]);
            state.store(b"next").unwrap();
            let state = State::resume(flash, SCOPE).unwrap();
            assert_eq!(state.load().unwrap(), b"next");
        },
    );
}

type TestQueue<'a> = Outbox<&'a mut TestFlash, 2, 24>;

fn same_queue(actual: &TestQueue<'_>, expected: &TestQueue<'_>) -> bool {
    actual.status() == expected.status() && actual.front() == expected.front()
}

fn interrupt_queue_change(
    banks: &Banks,
    apply: impl Fn(&mut TestQueue<'_>) -> Result<(), Error<PowerLoss>>,
) -> Banks {
    let mut original = TestFlash::boot(banks);
    let before = TestQueue::resume(&mut original, SCOPE).unwrap();
    let mut updated = TestFlash::boot(banks);
    let mut after = TestQueue::resume(&mut updated, SCOPE).unwrap();
    apply(&mut after).unwrap();
    interrupt_every_step(
        banks,
        |flash| {
            let mut queue = TestQueue::resume(flash, SCOPE)?;
            let result = apply(&mut queue);
            if result.is_err() {
                assert_eq!(queue.front(), Err(Error::Poisoned));
                assert_eq!(queue.status(), Err(Error::Poisoned));
                assert_eq!(queue.enqueue(b"more"), Err(Error::Poisoned));
            }
            result
        },
        |flash| {
            let mut queue = TestQueue::resume(flash, SCOPE).unwrap();
            assert!(same_queue(&queue, &before) || same_queue(&queue, &after));
            apply(&mut queue).unwrap();
            assert!(same_queue(&queue, &after));
            let mut queue = TestQueue::resume(flash, SCOPE).unwrap();
            assert!(same_queue(&queue, &after));
            // Check the tail even when the first entry is still pending.
            queue.enqueue_at(2, &[22; 24]).unwrap();
        },
    )
}

#[test]
fn interrupted_enqueue_response_and_consumption_retry_without_gaps_or_duplicates() {
    let mut flash = TestFlash::boot(&EMPTY);
    let mut queue = TestQueue::create(&mut flash, SCOPE).unwrap();
    queue.enqueue(&[11; 24]).unwrap();
    let banks = interrupt_queue_change(&flash.banks, |queue| queue.enqueue_at(2, &[22; 24]));
    let banks = interrupt_queue_change(&banks, |queue| queue.record_reply(1, &[33; 24]));
    let banks = interrupt_queue_change(&banks, |queue| queue.acknowledge(1));
    let mut flash = TestFlash::boot(&banks);
    let mut queue = TestQueue::resume(&mut flash, SCOPE).unwrap();
    assert_eq!(queue.front().unwrap().unwrap().sequence, 2);
    assert_eq!(queue.enqueue(b"third"), Ok(3));
}

#[test]
fn interrupted_recovery_always_preserves_the_newer_commit() {
    let mut flash = TestFlash::boot(&EMPTY);
    let mut state = State::create(&mut flash, SCOPE, b"before").unwrap();
    state.store(b"after").unwrap();
    // Model a reset just after the commit barrier and before retirement.
    flash.banks[Bank::A.index()][WORD_SIZE..2 * WORD_SIZE].fill(0xff);
    interrupt_every_step(
        &flash.banks,
        |flash| State::resume(flash, SCOPE).map(drop),
        |flash| {
            let mut state = State::resume(flash, SCOPE).unwrap();
            assert_eq!(state.load().unwrap(), b"after");
            state.store(b"next").unwrap();
            assert_eq!(
                State::resume(flash, SCOPE).unwrap().load().unwrap(),
                b"next"
            );
        },
    );
}

#[test]
fn damaged_latest_queue_does_not_fall_back_to_retired_state() {
    let mut flash = TestFlash::boot(&EMPTY);
    let mut queue = TestQueue::create(&mut flash, SCOPE).unwrap();
    queue.enqueue(&[11; 24]).unwrap();
    queue.enqueue(&[22; 24]).unwrap();
    queue.record_reply(1, &[33; 24]).unwrap();
    // This full image uses every byte of bank B, including the retirement word.
    for bit in 0..BANK_BYTES * 8 {
        let mut damaged = TestFlash::boot(&flash.banks);
        damaged.banks[Bank::B.index()][bit / 8] ^= 1 << (bit % 8);
        assert!(TestQueue::resume(&mut damaged, SCOPE).is_err(), "bit {bit}");
    }
    // Damage confined to the retired payload does not affect the committed data.
    flash.banks[Bank::A.index()][4 * WORD_SIZE] ^= 1;
    let queue = TestQueue::resume(&mut flash, SCOPE).unwrap();
    assert_eq!(
        queue.front().unwrap().unwrap().reply,
        Some([33; 24].as_slice())
    );
}

#[test]
fn inconsistent_generation_pairs_cannot_choose_a_winner() {
    let mut flash = TestFlash::boot(&EMPTY);
    let mut state = State::create(&mut flash, SCOPE, b"first").unwrap();
    state.store(b"next").unwrap();
    for invalid in [1_u64, 3, 4, u64::MAX - 1] {
        let marker = &mut flash.banks[Bank::B.index()][..WORD_SIZE];
        marker[..8].copy_from_slice(&invalid.to_le_bytes());
        marker[8..].copy_from_slice(&(!invalid).to_le_bytes());
        assert!(matches!(
            State::resume(&mut flash, SCOPE),
            Err(Error::Ambiguous)
        ));
    }
}
