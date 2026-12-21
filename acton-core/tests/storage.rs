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
