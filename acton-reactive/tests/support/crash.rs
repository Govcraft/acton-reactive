//! Run the same test binary as three independent voters. The parent passes
//! ephemeral credentials through private stdin pipes and observes durable
//! progress over stdout. No timing guesses are needed to hit a crash window.

use std::{
    io::{self, BufRead, BufReader, Write},
    net::SocketAddr,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::Duration,
};

use acton_reactive::{
    distributed::{DeliveryError, Node, NodeConfig, PeerId},
    durable::ReplicaConfig,
    prelude::{runtime, ActonApp},
};
use serde::{Deserialize, Serialize};

use super::{
    add, address,
    peers::{credentials, loopback, name, Credentials},
    Meter, WAIT,
};

const ROLE: &str = "ACTON_TEST_REPLICA_PROCESS";
const TEST: &str = "crash::kill_during_replication_and_recover_after_a_total_outage";
const LAST: u64 = 12;

#[derive(Serialize, Deserialize)]
struct Boot {
    keys: Credentials,
    group: [PeerId; 3],
    seeds: Vec<(PeerId, SocketAddr)>,
    client: (PeerId, SocketAddr),
    journal: PathBuf,
    resume: bool,
}

fn report(event: &str) -> io::Result<()> {
    let mut output = io::stdout().lock();
    writeln!(output, "ACTON {event}")?;
    output.flush()
}

async fn voter(boot: Boot) -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let identity = boot.keys.identity();
    let mut config =
        NodeConfig::new(loopback(), identity.clone()).seed(boot.client.0, boot.client.1, name());
    for peer in boot.group {
        if peer != identity.id() {
            config = config.allow(peer);
        }
    }
    for (peer, address) in boot.seeds {
        config = config.seed(peer, address, name());
    }
    let node = app.start_node(config)?;
    let settings = ReplicaConfig::new(address(), boot.group, boot.journal).allow(boot.client.0);
    let actor = if boot.resume {
        node.resume_replica::<Meter>(settings).await?
    } else {
        node.create_replica::<Meter>(settings).await?
    };
    report(&node.local_addr().to_string())?;
    if boot.resume {
        let status = actor
            .wait_for(Duration::from_secs(30), |s| {
                s.committed >= LAST && s.primary.is_some()
            })
            .await?;
        report(&format!("restored {}", status.primary.unwrap()))?;
    }
    actor
        .wait_for(Duration::from_secs(45), |s| {
            s.prepared == LAST + 1 && s.committed == LAST
        })
        .await?;
    report("prepared")?;
    // The parent SIGKILLs this process. A watchdog bounds orphan lifetime
    // even if the parent test is terminated by its own runner.
    runtime::time::sleep(Duration::from_secs(45)).await;
    app.shutdown_all().await
}

struct Voter {
    child: Child,
    events: runtime::mpsc::UnboundedReceiver<String>,
    address: SocketAddr,
}

impl Voter {
    async fn start(boot: &Boot) -> anyhow::Result<Self> {
        let child = Command::new(std::env::current_exe()?)
            .args(["--exact", TEST, "--nocapture", "--test-threads=1"])
            .env(ROLE, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let (tx, events) = runtime::mpsc::unbounded_channel();
        let mut worker = Self {
            child,
            events,
            address: loopback(),
        };
        let output = worker.child.stdout.take().unwrap();
        std::thread::Builder::new()
            .name("replica-reports".to_owned())
            .spawn(move || {
                for line in BufReader::new(output).lines().map_while(Result::ok) {
                    if let Some((_, event)) = line.split_once("ACTON ") {
                        if tx.send(event.to_owned()).is_err() {
                            break;
                        }
                    }
                }
            })?;
        serde_json::to_writer(worker.child.stdin.take().unwrap(), boot)?;
        worker.address = worker.next().await?.parse()?;
        Ok(worker)
    }

    async fn next(&mut self) -> anyhow::Result<String> {
        runtime::time::timeout(WAIT, self.events.recv())
            .await?
            .ok_or_else(|| anyhow::anyhow!("voter exited before reporting progress"))
    }
}

impl Drop for Voter {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct Harness {
    voters: [Option<Voter>; 3],
    keys: [Credentials; 3],
    group: [PeerId; 3],
    client: Node,
    dir: tempfile::TempDir,
}

impl Harness {
    async fn launch(&mut self, index: usize, resume: bool) -> anyhow::Result<()> {
        assert!(self.voters[index].is_none());
        let seeds = self
            .voters
            .iter()
            .enumerate()
            .filter_map(|(i, child)| child.as_ref().map(|voter| (self.group[i], voter.address)))
            .collect();
        let boot = Boot {
            keys: self.keys[index].clone(),
            group: self.group,
            seeds,
            client: (self.client.id(), self.client.local_addr()),
            journal: self.dir.path().join(format!("voter-{index}")),
            resume,
        };
        self.voters[index] = Some(Voter::start(&boot).await?);
        self.client.wait_connected(self.group[index], WAIT).await?;
        Ok(())
    }

    async fn kill(&mut self, index: usize) -> anyhow::Result<()> {
        let mut voter = self.voters[index].take().unwrap();
        voter.child.kill()?;
        let status = voter.child.wait()?;
        assert_eq!(
            std::os::unix::process::ExitStatusExt::signal(&status),
            Some(9)
        );
        self.client
            .wait_disconnected(self.group[index], WAIT)
            .await?;
        Ok(())
    }

    async fn report(&mut self, index: usize) -> anyhow::Result<String> {
        self.voters[index].as_mut().unwrap().next().await
    }
}

async fn run() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let [a, b, c, client] = credentials();
    let keys = [a, b, c];
    let group = keys.each_ref().map(|material| material.identity().id());
    let config = group.into_iter().fold(
        NodeConfig::new(loopback(), client.identity()),
        NodeConfig::allow,
    );
    let mut harness = Harness {
        voters: [None, None, None],
        keys,
        group,
        client: app.start_node(config)?,
        dir: tempfile::tempdir()?,
    };
    for i in 0..3 {
        harness.launch(i, false).await?;
    }
    let remote = harness.client.actor(&address());
    // Commands that have to commit follow the group through any election.
    let caller = harness.client.durable_actor::<Meter>(&address(), group)?;
    let primary = remote.wait_available(WAIT).await?;
    let lost = group.iter().position(|id| *id == primary).unwrap();
    assert_eq!(caller.ask(add(1, 1), WAIT).await?, (1, 4, 7));
    harness.kill(lost).await?;
    assert_ne!(remote.wait_available(WAIT).await?, primary);
    assert_eq!(caller.ask(add(1, 1), WAIT).await?, (1, 4, 7));
    for sequence in 2..=LAST {
        assert_eq!(
            caller.ask(add(sequence, 1), WAIT).await?,
            (sequence, sequence * 4, sequence * 7)
        );
    }
    harness.launch(lost, true).await?;
    let restored = harness.report(lost).await?;
    let leader = group
        .iter()
        .position(|id| restored == format!("restored {id}"))
        .unwrap();
    let active = harness.client.actor_at(group[leader], &address());
    active.wait_available(WAIT).await?;
    for i in 0..3 {
        if i != leader {
            harness.kill(i).await?;
        }
    }
    let pending = runtime::spawn(async move { active.ask(add(LAST + 1, 1)).await });
    assert_eq!(harness.report(leader).await?, "prepared");
    harness.kill(leader).await?;
    assert_eq!(
        runtime::time::timeout(WAIT, pending).await??,
        Err(DeliveryError::Disconnected)
    );

    // Either outcome of the interrupted write is legal. The same request
    // after the outage must produce exactly one advancement of the meter.
    for i in 0..3 {
        harness.launch(i, true).await?;
    }
    assert_eq!(caller.ask(add(13, 1), WAIT).await?, (13, 52, 91));
    assert_eq!(caller.ask(add(14, 1), WAIT).await?, (14, 56, 98));
    drop(harness);
    app.shutdown_all().await
}

#[test]
fn kill_during_replication_and_recover_after_a_total_outage() -> anyhow::Result<()> {
    if std::env::var_os(ROLE).is_some() {
        let boot = serde_json::from_reader(io::stdin().lock())?;
        runtime::block_on(voter(boot))
    } else {
        runtime::block_on(run())
    }
}
