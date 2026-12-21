use acton_monitor::{ADJUSTED, Backlog, NORMAL, Observation, Packet, Transport};
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::UdpSocket,
    process::{Child, Command, Stdio},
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
    let dir = tempfile::tempdir()?;
    let log = dir.path().join("run.csv");
    let mut host = Gateway(
        Command::new(env!("CARGO_BIN_EXE_monitor-host"))
            .arg("127.0.0.1")
            .arg(&log)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?,
    );
    let key = [37; 32];
    host.0.stdin.take().unwrap().write_all(&key)?;
    let mut output = BufReader::new(host.0.stdout.take().unwrap());
    let mut ready = String::new();
    output.read_line(&mut ready)?;
    let port: u16 = ready.trim().strip_prefix("READY ").unwrap().parse()?;
    let socket = UdpSocket::bind(("127.0.0.1", 0))?;
    socket.set_read_timeout(Some(Duration::from_secs(3)))?;
    socket.connect(("127.0.0.1", port))?;
    socket.send(&[0; 64])?;
    let mut board = Transport::device(&key);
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
        };
        assert_eq!(limit, if i == 1 { NORMAL } else { ADJUSTED });
        backlog.record(sample);
        let payload = board.send(sample, &mut buf)?;
        socket.send(payload)?;
        if i == 1 {
            // A stale datagram and a new packet carrying the same request.
            socket.send(payload)?;
            socket.send(board.send(sample, &mut buf)?)?;
        }
        let n = socket.recv(&mut buf)?;
        let control = board.accept(&mut buf[..n], &mut backlog)?;
        assert_eq!(control.disconnect, i == 2);
    }
    let mut result = String::new();
    output.read_to_string(&mut result)?;
    assert!(host.0.wait()?.success(), "{result}");
    assert!(result.contains("PASS "));
    let csv = std::fs::read_to_string(log)?;
    assert_eq!(csv.lines().count(), 8);
    assert!(csv.contains("4,2,29,28,1,offline,0"));
    Ok(())
}
