use acton_core::{
    executor::Scheduler,
    link::{Error, Frame, Route, datagram::MAX_PACKET_LEN},
};
use acton_monitor::{
    ADJUSTED, Backlog, CAPACITY, Decision, Execution, Incoming, NORMAL, Observation, Response,
    Tick, Transport, drive, drive_routed,
};

fn sample(sequence: u32) -> Observation {
    Observation {
        sequence,
        degrees: 29,
        limit: NORMAL,
        alarm: false,
        signal: None,
        dropped: 0,
        execution: Execution::Board,
    }
}

#[test]
fn rpc_with_the_same_correlation_and_payload_cannot_acknowledge_a_reading() {
    let mut host = Transport::gateway(&[4; 32]);
    let mut board = Transport::device(&[4; 32]);
    let mut pending = Backlog::default();
    pending.record(sample(1));
    let session = board.connected().unwrap();
    let mut a = [0; MAX_PACKET_LEN];
    let mut b = [0; MAX_PACKET_LEN];

    let rpc = Frame::request(Route::new(session, 1, 1).unwrap(), 1, b"test").unwrap();
    let n = board.seal_rpc(rpc, &mut a).unwrap().len();
    assert_eq!(host.receive_packet(&mut a[..n]), Ok(Incoming::Rpc(rpc)));
    let reply = rpc.reply(&[ADJUSTED, 1]).unwrap();
    let reply_len = host.seal_rpc(reply, &mut b).unwrap().len();
    let mut replay = b;
    assert_eq!(
        board.accept_packet(&mut b[..reply_len], &mut pending),
        Ok(Response::Rpc(reply))
    );
    assert_eq!(pending.front(), Some(sample(1)));
    assert_eq!(pending.limit(), NORMAL);

    let n = board.send(sample(1), &mut a).unwrap().len();
    let (call, _) = host.receive(&mut a[..n]).unwrap();
    assert_eq!(board.seal_rpc(call, &mut b), Err(Error::Stale));
    let command = Decision {
        limit: ADJUSTED,
        disconnect: true,
    };
    let m = host.answer(call, command, &mut b).unwrap().len();
    assert_eq!(board.accept(&mut b[..m], &mut pending), Ok(command));
    assert_eq!(pending.pending(), 0);
    assert_eq!(
        board.accept_packet(&mut replay[..reply_len], &mut pending),
        Err(Error::Stale)
    );
    let n = host.seal_rpc(reply, &mut b).unwrap().len();
    board.connected().unwrap();
    assert_eq!(
        board.accept_packet(&mut b[..n], &mut pending),
        Err(Error::Stale)
    );
}

#[test]
fn invalid_or_previous_session_replies_cannot_dequeue_a_sample() {
    let mut host = Transport::gateway(&[3; 32]);
    let mut board = Transport::device(&[3; 32]);
    let mut pending = Backlog::default();
    let mut a = [0; MAX_PACKET_LEN];
    let mut b = [0; MAX_PACKET_LEN];
    pending.record(sample(1));
    let command = Decision {
        limit: ADJUSTED,
        disconnect: false,
    };
    for round in 1..=2 {
        if round == 1 {
            board.connected().unwrap();
        }
        let n = board.send(pending.front().unwrap(), &mut a).unwrap().len();
        let (call, data) = host.receive(&mut a[..n]).unwrap();
        assert_eq!(data, sample(1));
        let end = host.answer(call, command, &mut b).unwrap().len();
        let mut damaged = b;
        damaged[end - 1] ^= 1;
        assert!(board.accept(&mut damaged[..end], &mut pending).is_err());
        if round == 1 {
            board.connected().unwrap();
            assert_eq!(board.accept(&mut b[..end], &mut pending), Err(Error::Stale));
            assert_eq!(pending.limit(), NORMAL);
            assert_eq!(pending.pending(), 1);
        } else {
            assert_eq!(board.accept(&mut b[..end], &mut pending), Ok(command));
            assert_eq!(pending.limit(), ADJUSTED);
            assert_eq!(pending.pending(), 0);
        }
    }
}

#[test]
fn a_silent_gateway_cannot_stall_the_next_local_alarm() {
    static SCHEDULER: Scheduler<4> = Scheduler::new();
    let mut host = Transport::gateway(&[8; 32]);
    let mut board = Transport::device(&[8; 32]);
    let session = board.connected().unwrap();
    let mut outgoing = [0; MAX_PACKET_LEN];
    let mut incoming = [0; MAX_PACKET_LEN];
    let mut samples = Vec::new();
    let mut lost = 0;
    let mut time = 0;
    drive_routed(
        &SCHEDULER,
        core::future::pending(),
        |pending, radio| {
            radio.advance(time, Some(session));
            if let Some(head) = pending.front() {
                let n = board.send(head, &mut outgoing).unwrap().len();
                let (call, _) = host.receive(&mut outgoing[..n]).unwrap();
                let command = Decision {
                    limit: ADJUSTED,
                    disconnect: false,
                };
                let n = host.answer(call, command, &mut incoming).unwrap().len();
                board.accept(&mut incoming[..n], pending).unwrap();
            }
            if radio
                .next_packet(&mut board, &mut outgoing)
                .unwrap()
                .is_some()
            {
                lost += 1;
            }
            let tick = match time {
                0 | 500 | 1000 => Tick::Sample(Some(-61)),
                1400 => Tick::Stop,
                _ => Tick::Idle,
            };
            time += 50;
            tick
        },
        |sample| samples.push((sample.sequence, sample.alarm, sample.execution)),
    );
    assert_eq!(lost, 2);
    assert_eq!(
        samples,
        [
            (1, false, Execution::Board),
            (2, true, Execution::Board),
            (3, true, Execution::Board),
        ]
    );
}

#[test]
fn pending_radio_does_not_stop_local_alarms_or_overwrite_accepted_work() {
    static SCHEDULER: Scheduler<4> = Scheduler::new();
    let mut samples = Vec::new();
    let mut n = 0;
    drive(
        &SCHEDULER,
        core::future::pending(),
        |pending| {
            if n == CAPACITY + 2 {
                assert_eq!(pending.pending(), CAPACITY);
                assert_eq!(pending.front().unwrap().sequence, 1);
                return Tick::Stop;
            }
            n += 1;
            Tick::Sample(None)
        },
        |sample| samples.push(sample),
    );
    assert_eq!(samples.len(), CAPACITY + 2);
    assert!(samples[CAPACITY].alarm);
    assert!(!samples[CAPACITY + 1].alarm);
}

#[test]
fn readings_cross_the_outage_in_order_with_the_new_threshold() {
    static SCHEDULER: Scheduler<4> = Scheduler::new();
    let mut host = Transport::gateway(&[5; 32]);
    let mut board = Transport::device(&[5; 32]);
    board.connected().unwrap();
    let mut n = 0;
    let mut samples = Vec::new();
    let mut delivered = Vec::new();
    drive(
        &SCHEDULER,
        core::future::pending(),
        |pending| {
            if n == 6 {
                board.connected().unwrap();
            }
            if n == 1 || n >= 6 {
                while let Some(head) = pending.front() {
                    let mut a = [0; MAX_PACKET_LEN];
                    let mut b = [0; MAX_PACKET_LEN];
                    let size = board.send(head, &mut a).unwrap().len();
                    let (call, observation) = host.receive(&mut a[..size]).unwrap();
                    delivered.push(observation);
                    let command = Decision {
                        limit: ADJUSTED,
                        disconnect: n == 1,
                    };
                    let end = host.answer(call, command, &mut b).unwrap().len();
                    assert_eq!(board.accept(&mut b[..end], pending).unwrap(), command);
                }
            }
            if n == 7 {
                return Tick::Stop;
            }
            let signal = if n == 0 || n == 6 { Some(-57) } else { None };
            n += 1;
            Tick::Sample(signal)
        },
        |sample| samples.push(sample),
    );
    assert_eq!(delivered, samples);
    assert!(samples[1].alarm);
    assert_eq!(samples[1].degrees, 29);
    assert_eq!(samples[1].signal, None);
    assert_eq!(samples[6].signal, Some(-57));
}
