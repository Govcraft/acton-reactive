//! Sender commitments and receiver receipts must survive different failures.
#![cfg(all(unix, feature = "ordered"))]

#[path = "support/mesh.rs"]
mod mesh;
#[path = "../examples/support/peers.rs"]
mod peers;

use acton_reactive::{
    distributed::{AgentUri, DeliveryError, RemoteRequest},
    durable::{
        DurableActor, DurableRequest, Outbox, RecordedInput, ReplicaConfig, ReplicaHandle,
        ReplicaRole,
    },
    prelude::*,
};
use acton_test::prelude::acton_test;
use mesh::Mesh;
use serde::{Deserialize, Serialize};
use std::{path::Path, time::Duration};

const WAIT: Duration = Duration::from_secs(10);

fn address(path: &str) -> AgentUri {
    AgentUri::parse(&format!(
        "agent://lab.example/{path}/book_01h455vb4pex5vsknk084sn02q"
    ))
    .unwrap()
}

#[acton_message(wire)]
enum Entry {
    Add(u64),
    Inspect,
    Invalid,
}

impl Request for Entry {
    type Response = (u64, u64);
}
impl RemoteRequest for Entry {
    const MESSAGE_TYPE: &'static str = "example.ledger.v1";
}

#[derive(Serialize, Deserialize, Default)]
struct Accounts {
    total: u64,
    tick: u64,
}

impl DurableActor for Accounts {
    const SCHEMA: &'static str = "accounts.v1";
    type Command = Entry;
    type Reply = (u64, u64);
    fn apply(&mut self, command: Entry, input: RecordedInput) -> Self::Reply {
        if let Entry::Add(amount) = command {
            self.total += amount;
            self.tick = input.tick;
        }
        (self.total, self.tick)
    }
}

#[derive(Serialize, Deserialize, Default)]
struct Orders(Accounts);

impl DurableActor for Orders {
    const SCHEMA: &'static str = "orders.v1";
    type Command = Entry;
    type Reply = (u64, u64);
    fn apply(&mut self, command: Entry, input: RecordedInput) -> Self::Reply {
        if matches!(command, Entry::Invalid) {
            self.0.total += 9000;
        }
        self.0.apply(command, input)
    }
    fn emit(
        &self,
        command: &Entry,
        input: RecordedInput,
        _reply: &Self::Reply,
        outbox: &mut Outbox<'_>,
    ) -> Result<(), DeliveryError> {
        match command {
            Entry::Add(_) => outbox.send::<Accounts>("ledger", command, input),
            Entry::Invalid => {
                outbox.send::<Accounts>("ledger", &Entry::Add(999), input)?;
                outbox.send::<Accounts>("missing", &Entry::Add(1), input)
            }
            Entry::Inspect => Ok(()),
        }
    }
}

const fn order(sequence: u64, n: u64) -> DurableRequest<Entry> {
    DurableRequest::new(sequence, Entry::Add(n)).with_input(RecordedInput {
        tick: sequence * 100,
        seed: 17,
    })
}

fn config(mesh: &Mesh, path: &Path, index: usize, key: &str) -> ReplicaConfig {
    ReplicaConfig::new(address(key), mesh.ids, path.join(format!("{key}-{index}")))
        .allow(mesh.caller.id())
        .with_pulse(Duration::from_millis(30))
}

async fn senders(
    mesh: &Mesh,
    path: &Path,
    resume: bool,
) -> anyhow::Result<Vec<ReplicaHandle<Orders>>> {
    let mut group = Vec::new();
    for (i, node) in mesh.voters.iter().enumerate() {
        let settings = config(mesh, path, i, "orders").send_to::<Accounts>(
            "ledger",
            &address("ledger"),
            mesh.ids,
        )?;
        group.push(if resume {
            node.resume_replica(settings).await?
        } else {
            node.create_replica(settings).await?
        });
    }
    Ok(group)
}

async fn receivers(mesh: &Mesh, path: &Path) -> anyhow::Result<Vec<ReplicaHandle<Accounts>>> {
    let mut group = Vec::new();
    for (i, node) in mesh.voters.iter().enumerate() {
        let settings =
            config(mesh, path, i, "ledger").receive_from::<Orders>(&address("orders"), mesh.ids)?;
        group.push(node.create_replica(settings).await?);
    }
    Ok(group)
}

#[acton_test]
async fn state_receipt_and_outputs_recover_together_after_compaction() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let mesh = Mesh::start(&app)?;
    let group = senders(&mesh, dir.path(), false).await?;
    let orders = mesh
        .caller
        .durable_actor::<Orders>(&address("orders"), mesh.ids)?;
    assert_eq!(
        orders
            .ask(DurableRequest::new(1, Entry::Invalid), WAIT)
            .await,
        Err(DeliveryError::Denied)
    );
    for n in 1..=9 {
        let expected = (n * (n + 1) / 2, n * 100);
        assert_eq!(orders.ask(order(n, n), WAIT).await?, expected);
        assert_eq!(orders.ask(order(n, n), WAIT).await?, expected);
    }
    for member in &group {
        member
            .wait_for(WAIT, |s| {
                s.pending_deliveries == 9 && s.snapshot_through == 8
            })
            .await?;
    }
    for member in group {
        member.shutdown().await;
    }
    let resumed = senders(&mesh, dir.path(), true).await?;
    let _receivers = receivers(&mesh, dir.path()).await?;
    for member in &resumed {
        member
            .wait_for(WAIT, |s| s.pending_deliveries == 0 && s.committed == 18)
            .await?;
    }
    let ledger = mesh
        .caller
        .durable_actor::<Accounts>(&address("ledger"), mesh.ids)?;
    assert_eq!(
        ledger
            .ask(DurableRequest::new(1, Entry::Inspect), WAIT)
            .await?,
        (45, 900)
    );
    assert_eq!(orders.ask(order(9, 9), WAIT).await?, (45, 900));
    assert_eq!(
        ledger
            .ask(DurableRequest::new(2, Entry::Inspect), WAIT)
            .await?,
        (45, 900)
    );
    app.shutdown_all().await
}

#[acton_test]
async fn a_new_primary_relays_the_committed_head_after_the_sender_stops() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let mesh = Mesh::start(&app)?;
    let mut group = senders(&mesh, dir.path(), false).await?;
    let orders = mesh
        .caller
        .durable_actor::<Orders>(&address("orders"), mesh.ids)?;
    assert_eq!(orders.ask(order(1, 17), WAIT).await?, (17, 100));
    for member in &group {
        member.wait_for(WAIT, |s| s.pending_deliveries == 1).await?;
    }
    let old = group
        .iter()
        .position(|m| m.status().role == ReplicaRole::Primary)
        .unwrap();
    group.remove(old).shutdown().await;
    let targets = receivers(&mesh, dir.path()).await?;
    assert_eq!(orders.ask(order(2, 25), WAIT).await?, (42, 200));
    for member in &group {
        member
            .wait_for(WAIT, |s| {
                s.view > 0 && s.pending_deliveries == 0 && s.committed == 4
            })
            .await?;
    }
    for member in &targets {
        member.wait_for(WAIT, |s| s.committed == 2).await?;
    }
    let ledger = mesh
        .caller
        .durable_actor::<Accounts>(&address("ledger"), mesh.ids)?;
    assert_eq!(
        ledger
            .ask(DurableRequest::new(1, Entry::Inspect), WAIT)
            .await?,
        (42, 200)
    );
    app.shutdown_all().await
}

#[acton_test]
async fn offline_inbox_restarts_before_delivery_and_before_consuming_the_reply(
) -> anyhow::Result<()> {
    use acton_reactive::durable::InboxError;
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let mesh = Mesh::start(&app)?;
    let path = dir.path().join("inbox");
    let account = mesh
        .caller
        .durable_actor::<Accounts>(&address("ledger"), mesh.ids)?;
    assert!(account.resume_inbox(&path).await.is_err());
    let mut mail = account.create_inbox(&path).await?;
    assert!(account.resume_inbox(&path).await.is_err());
    mail.enqueue(&order(1, 17)).await?;
    mail.enqueue(&order(1, 17)).await?;
    assert!(matches!(
        mail.enqueue(&order(1, 19)).await,
        Err(InboxError::Delivery(DeliveryError::Conflict))
    ));
    assert!(mail.enqueue(&order(3, 99)).await.is_err());
    mail.enqueue(&order(2, 25)).await?;
    assert!(matches!(
        mail.next(Duration::from_millis(30)).await,
        Err(InboxError::Delivery(DeliveryError::Timeout))
    ));
    assert!(mail.acknowledge(1).await.is_err());
    drop(mail);
    let other = mesh
        .caller
        .durable_actor::<Accounts>(&address("different"), mesh.ids)?;
    assert!(other.resume_inbox(&path).await.is_err());
    let voter = mesh.voters[0].durable_actor::<Accounts>(&address("ledger"), mesh.ids)?;
    assert!(voter.resume_inbox(&path).await.is_err());
    let targets = receivers(&mesh, dir.path()).await?;
    // The remote commit can arrive before the local reply hits disk.
    assert_eq!(account.ask(order(1, 17), WAIT).await?, (17, 100));
    let mut mail = account.resume_inbox(&path).await?;
    assert_eq!(mail.status().await?.pending, 2);
    assert_eq!(mail.next(WAIT).await?, Some((1, (17, 100))));
    assert!(mail.status().await?.ready);
    assert!(mail.acknowledge(2).await.is_err());
    drop(mail);
    let mut mail = account.resume_inbox(&path).await?;
    assert_eq!(mail.next(Duration::ZERO).await?, Some((1, (17, 100))));
    mail.acknowledge(1).await?;
    mail.acknowledge(1).await?;
    assert_eq!(mail.next(WAIT).await?, Some((2, (42, 200))));
    mail.acknowledge(2).await?;
    drop(mail);
    let mut mail = account.resume_inbox(&path).await?;
    assert_eq!(mail.status().await?.acknowledged, 2);
    assert_eq!(mail.next(WAIT).await?, None);
    for member in &targets {
        member.wait_for(WAIT, |s| s.committed == 2).await?;
    }
    app.shutdown_all().await
}

#[acton_test]
async fn inbox_is_bounded_and_stops_on_uncertain_local_writes() -> anyhow::Result<()> {
    use acton_reactive::durable::InboxError;
    let dir = tempfile::tempdir()?;
    let mut app = ActonApp::launch_async().await;
    let mesh = Mesh::start(&app)?;
    let path = dir.path().join("queue");
    let account = mesh
        .caller
        .durable_actor::<Accounts>(&address("ledger"), mesh.ids)?;
    let mut mail = account.create_inbox(&path).await?;
    for n in 1..=64 {
        mail.enqueue(&order(n, n)).await?;
    }
    mail.enqueue(&order(64, 64)).await?;
    assert!(matches!(
        mail.enqueue(&order(65, 65)).await,
        Err(InboxError::Delivery(DeliveryError::Busy))
    ));
    drop(mail);
    assert_eq!(
        account.resume_inbox(&path).await?.status().await?.pending,
        64
    );
    let path = dir.path().join("damaged");
    let mut mail = account.create_inbox(&path).await?;
    std::fs::remove_file(path.with_added_extension("lock"))?;
    assert!(matches!(
        mail.enqueue(&order(1, 17)).await,
        Err(InboxError::Storage(_))
    ));
    assert!(matches!(mail.status().await, Err(InboxError::Storage(_))));
    drop(mail);
    assert!(account.resume_inbox(&path).await.is_err());
    app.shutdown_all().await
}

#[acton_test]
async fn local_replicas_report_one_committed_checkpoint_and_reject_remote_commands(
) -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let mesh = Mesh::start(&app)?;
    let dir = tempfile::tempdir()?;
    let key = address("controller");
    let settings = |index: usize| {
        ReplicaConfig::new(key.clone(), mesh.ids, dir.path().join(index.to_string()))
            .with_pulse(Duration::from_millis(30))
    };
    let mixed = settings(0).local_only().allow(mesh.caller.id());
    assert!(mesh.voters[0]
        .create_replica::<Accounts>(mixed)
        .await
        .is_err());
    let mut handles = Vec::new();
    for (index, node) in mesh.voters.iter().enumerate() {
        handles.push(
            node.create_replica::<Accounts>(settings(index).local_only())
                .await?,
        );
    }
    let leader = handles
        .iter()
        .position(|h| h.status().role == ReplicaRole::Primary)
        .unwrap();
    let primary = &handles[leader];
    assert_eq!(primary.submit(order(1, 42), WAIT).await?, (42, 100));
    for (i, handle) in handles.iter().enumerate() {
        handle.wait_for(WAIT, |s| s.committed == 1).await?;
        let point = handle.checkpoint()?;
        assert_eq!(point.local_sequence, Some(u64::from(i == leader)));
        assert_eq!(point.status.committed, 1);
        assert_eq!(point.state.total, 42);
        assert_eq!(
            mesh.voters[i].actor(&key).peer(),
            Err(DeliveryError::NoRoute)
        );
    }
    for (i, handle) in handles.iter().enumerate() {
        if i != leader {
            handle.shutdown().await;
        }
    }
    assert_eq!(
        primary
            .submit(order(2, 23), Duration::from_millis(150))
            .await,
        Err(DeliveryError::Timeout)
    );
    let point = primary.checkpoint()?;
    assert_eq!((point.status.prepared, point.status.committed), (2, 1));
    assert_eq!(point.local_sequence, Some(1));
    assert_eq!(point.state.total, 42);
    primary.shutdown().await;
    let public = mesh
        .ids
        .into_iter()
        .fold(settings(leader), ReplicaConfig::allow);
    assert!(mesh.voters[leader]
        .resume_replica::<Accounts>(public)
        .await
        .is_err());
    app.shutdown_all().await
}
