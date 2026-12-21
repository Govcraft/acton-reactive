use acton_monitor::{
    ADJUSTED, Backlog, Execution, NORMAL, Observation, Packet, Response, Tick, Transport,
    drive_routed,
};
use acton_reactive::portable::executor::Scheduler;
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::UdpSocket,
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
    time::Duration,
};

struct Gateway(Child);

impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn process_handles_an_invalid_packet_a_retry_and_a_new_radio_session() -> anyhow::Result<()> {
    exercise(None)
}

#[test]
fn a_remote_controller_waits_for_a_persisted_board_reading() -> anyhow::Result<()> {
    exercise(Some(27))
}

fn credentials(root: &Path) -> anyhow::Result<()> {
    use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};

    let mut params = CertificateParams::default();
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    let signer = KeyPair::generate()?;
    let ca = params.self_signed(&signer)?;
    let issuer = Issuer::new(params, signer);
    for role in ["gateway", "operator"] {
        fs::create_dir(root.join(role))?;
        let key = KeyPair::generate()?;
        let leaf =
            CertificateParams::new(vec!["localhost".to_owned()])?.signed_by(&key, &issuer)?;
        fs::write(root.join(role).join("ca.der"), ca.der())?;
        fs::write(root.join(role).join("cert.der"), leaf.der())?;
        fs::write(root.join(role).join("key.der"), key.serialize_der())?;
    }
    for (a, b) in [("gateway", "operator"), ("operator", "gateway")] {
        fs::copy(root.join(a).join("cert.der"), root.join(b).join("peer.der"))?;
    }
    Ok(())
}

struct Session {
    host: Gateway,
    output: BufReader<ChildStdout>,
    control_address: Option<String>,
    socket: UdpSocket,
    board: Transport,
}

fn launch(log: &Path, control: Option<&Path>, key: [u8; 32]) -> anyhow::Result<Session> {
    let mut start = Command::new(env!("CARGO_BIN_EXE_monitor-host"));
    start.arg("127.0.0.1").arg(log);
    if let Some(root) = control {
        credentials(root)?;
        start
            .args(["--control", "127.0.0.1:0"])
            .arg(root.join("gateway"));
    }
    let mut host = Gateway(start.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?);
    host.0.stdin.take().unwrap().write_all(&key)?;
    let mut output = BufReader::new(host.0.stdout.take().unwrap());
    let mut ready = String::new();
    output.read_line(&mut ready)?;
    let mut endpoints = ready
        .trim()
        .strip_prefix("READY ")
        .unwrap()
        .split_whitespace();
    let port: u16 = endpoints.next().unwrap().parse()?;
    let control_address = endpoints.next().map(str::to_owned);
    assert_eq!(control_address.is_some(), control.is_some());
    assert_eq!(endpoints.next(), None);
    let socket = UdpSocket::bind(("127.0.0.1", 0))?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.connect(("127.0.0.1", port))?;
    Ok(Session {
        host,
        output,
        control_address,
        socket,
        board: Transport::device(&key),
    })
}

fn exercise(remote: Option<u8>) -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("run.csv");
    let Session {
        mut host,
        mut output,
        control_address,
        socket,
        mut board,
    } = launch(&log, remote.map(|_| dir.path()), [37; 32])?;
    let target = remote.unwrap_or(ADJUSTED);
    let operator = dir.path().join("operator");
    let mut control = None;
    if let Some(limit) = remote {
        let address = control_address.as_deref().unwrap();
        let set = |value: u8| {
            Command::new(env!("CARGO_BIN_EXE_monitor-host"))
                .args(["set", address, "localhost"])
                .arg(&operator)
                .arg(value.to_string())
                .stdout(Stdio::piped())
                .spawn()
        };
        let mut client = Gateway(set(limit)?);
        let mut lines = BufReader::new(client.0.stdout.take().unwrap());
        let mut pending = String::new();
        lines.read_line(&mut pending)?;
        assert!(pending.starts_with("PENDING 27 for agent://"), "{pending}");
        control = Some((client, lines));
    }
    socket.send(&[0; 64])?;
    let mut backlog = Backlog::default();
    let mut buf = [0; size_of::<Packet>()];
    board.connected()?;
    for i in 1..=7 {
        if i == 3 {
            board.connected()?;
        }
        let degrees = if i % 2 == 1 { 24 } else { 29 };
        let limit = backlog.limit();
        let sample = Observation {
            sequence: i,
            signal: (!(3..=6).contains(&i)).then_some(-61),
            degrees,
            limit,
            alarm: degrees >= limit,
            dropped: 0,
            execution: Execution::Board,
        };
        assert_eq!(limit, if i == 1 { NORMAL } else { target });
        backlog.record(sample);
        let payload = board.send(sample, &mut buf)?;
        socket.send(payload)?;
        if i == 1 {
            // A stale datagram and a new packet carrying the same request.
            socket.send(payload)?;
            socket.send(board.send(sample, &mut buf)?)?;
        }
        let n = socket.recv(&mut buf)?;
        let decision = board.accept(&mut buf[..n], &mut backlog)?;
        assert_eq!(decision.limit, target);
        assert_eq!(decision.disconnect, i == 2);
        if let Some((client, lines)) = &mut control {
            if i == 1 {
                assert!(client.0.try_wait()?.is_none());
            } else if i == 2 {
                let mut result = String::new();
                lines.read_to_string(&mut result)?;
                assert!(client.0.wait()?.success());
                assert!(
                    result.contains("APPLIED 27 at reading 2 for agent://"),
                    "{result}"
                );
                assert!(fs::read_to_string(&log)?.contains("2,1,29,27,1,-61,0"));
            }
        }
    }
    let mut result = String::new();
    output.read_to_string(&mut result)?;
    assert!(host.0.wait()?.success(), "{result}");
    assert!(result.contains("PASS "));
    let csv = std::fs::read_to_string(log)?;
    assert_eq!(csv.lines().count(), 8);
    assert!(csv.contains(&format!("4,2,29,{target},1,offline,0")));
    Ok(())
}

#[test]
fn the_same_sensor_uses_the_host_actor_before_and_after_an_offline_interval() -> anyhow::Result<()>
{
    static SCHEDULER: Scheduler<4> = Scheduler::new();
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("routed.csv");
    let Session {
        mut host,
        mut output,
        socket,
        mut board,
        ..
    } = launch(&log, None, [41; 32])?;
    let mut session = Some(board.connected()?);
    let mut time = 0u64;
    let mut readings = Vec::new();
    drive_routed(
        &SCHEDULER,
        core::future::pending(),
        |queue, calls| {
            // Drive the actual board actors and UDP process with a simulated
            // clock. A reply deadline here indicates a broken test fixture.
            let now = time;
            time += 10;
            assert!(now < 3500, "the gateway did not finish");
            if now == 3000 {
                assert!(session.is_none());
                session = Some(board.connected().unwrap());
            }
            calls.advance(now, session);
            if session.is_some() {
                let mut buf = [0; size_of::<Packet>()];
                let mut sent = false;
                if let Some(bytes) = calls.next_packet(&mut board, &mut buf).unwrap() {
                    socket.send(bytes).unwrap();
                    sent = true;
                } else if let Some(head) = queue.front() {
                    if head.sequence == 1 {
                        // The gateway deliberately loses the first receipt.
                        socket.send(board.send(head, &mut buf).unwrap()).unwrap();
                    }
                    socket.send(board.send(head, &mut buf).unwrap()).unwrap();
                    sent = true;
                }
                if sent {
                    let sequence = queue.front().map(|s| s.sequence);
                    let n = socket.recv(&mut buf).unwrap();
                    match board.accept_packet(&mut buf[..n], queue).unwrap() {
                        Response::Rpc(frame) => calls.reply(frame).unwrap(),
                        Response::Recorded(ack) if ack.disconnect => session = None,
                        Response::Recorded(_) if sequence == Some(7) => return Tick::Stop,
                        Response::Recorded(_) => {}
                    }
                }
            }
            if now.is_multiple_of(500) {
                Tick::Sample(session.map(|_| -61))
            } else {
                Tick::Idle
            }
        },
        |reading| readings.push(reading.execution),
    );
    use Execution::{Board, Gateway};
    assert_eq!(
        readings,
        [Board, Gateway, Board, Board, Board, Board, Gateway]
    );
    let mut result = String::new();
    output.read_to_string(&mut result)?;
    assert!(host.0.wait()?.success(), "{result}");
    assert_eq!(
        result
            .lines()
            .filter(|line| line.starts_with("CHECK "))
            .collect::<Vec<_>>(),
        ["CHECK 2 29 28 1", "CHECK 7 24 28 0"]
    );
    let saved = fs::read_to_string(log)?;
    assert!(saved.contains("2,1,29,28,1,-61,0,gateway"));
    assert!(saved.contains("3,2,31,28,1,offline,0,board"));
    assert!(saved.contains("7,2,24,28,0,-61,0,gateway"));
    Ok(())
}
