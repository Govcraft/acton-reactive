//! A single-session dashboard. One ephemeral channel key arrives on stdin.
#![forbid(unsafe_code)]

use acton_monitor::{ADJUSTED, Decision, Observation, Packet, Transport};
use acton_reactive::prelude::*;
use anyhow::{Context, ensure};
use async_io::Async;
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, UdpSocket},
    sync::{Arc, Mutex},
    time::Duration,
};
use zeroize::Zeroizing;

#[acton_actor]
struct Dashboard;

#[acton_actor]
struct Supervisor;

#[acton_actor]
struct Storage;

#[acton_message]
struct Reading {
    session: u32,
    sample: Observation,
}

#[acton_message]
struct Save(Reading);

#[acton_message]
struct Display(Reading);

#[derive(Debug, Clone, Copy)]
struct Receipt {
    decision: Decision,
    repeated: bool,
    complete: bool,
}

impl Request for Save {
    type Response = Option<Receipt>;
}
impl Request for Reading {
    type Response = Option<Receipt>;
}

#[derive(Default)]
struct Progress {
    last: Option<(Reading, Receipt)>,
    paused: Option<u32>,
    offline: usize,
    hot: bool,
    cool: bool,
    retried: bool,
}

impl Progress {
    fn store(&mut self, file: &mut File, value: Reading) -> anyhow::Result<Receipt> {
        let sample = value.sample;
        let mut next = 1;
        if let Some((prior, receipt)) = &self.last {
            if prior.sample == sample {
                self.retried = true;
                return Ok(Receipt {
                    repeated: true,
                    ..*receipt
                });
            }
            next = prior
                .sample
                .sequence
                .checked_add(1)
                .context("sequence exhausted")?;
        }
        ensure!(
            next == sample.sequence && sample.dropped == 0,
            "missing readings"
        );
        let mut disconnect = false;
        let mut recovered = false;
        if let Some(session) = self.paused {
            if value.session > session && sample.limit == ADJUSTED {
                if sample.signal.is_none() {
                    self.offline += 1;
                    self.hot |= sample.alarm;
                    self.cool |= !sample.alarm;
                } else {
                    recovered = self.offline >= 4 && self.hot && self.cool;
                }
            }
        } else if sample.signal.is_some() && sample.limit == ADJUSTED {
            self.paused = Some(value.session);
            disconnect = true;
        }
        let receipt = Receipt {
            decision: Decision {
                limit: ADJUSTED,
                disconnect,
            },
            repeated: false,
            complete: recovered && self.retried,
        };
        writeln!(
            file,
            "{},{},{},{},{},{},{}",
            sample.sequence,
            value.session,
            sample.degrees,
            sample.limit,
            u8::from(sample.alarm),
            sample
                .signal
                .map_or_else(|| "offline".into(), |v| v.to_string()),
            sample.dropped
        )?;
        file.sync_data()?;
        self.last = Some((value, receipt));
        Ok(receipt)
    }
}

async fn actors(app: &mut ActorRuntime, file: File) -> ActorHandle {
    let mut display = app.new_actor::<Dashboard>();
    display.act_on_sync::<Display>(|_, ctx| {
        let data = &ctx.message().0;
        let s = data.sample;
        println!(
            "SAMPLE {} {} {} {} {} {}",
            s.sequence,
            data.session,
            s.degrees,
            s.limit,
            u8::from(s.alarm),
            if s.signal.is_some() {
                "online"
            } else {
                "offline"
            }
        );
    });
    let dashboard = display.start().await;
    let journal = Arc::new(Mutex::new((Progress::default(), file)));
    let mut storage = app.new_actor::<Storage>();
    storage.mutate_on::<Save>(move |_, ctx| {
        let reply = ctx.reply_envelope();
        let reading = ctx.message().0.clone();
        let journal = journal.clone();
        Reply::pending(async move {
            let saved = runtime::task::spawn_blocking(move || {
                let mut lock = journal.lock().ok()?;
                let (progress, output) = &mut *lock;
                progress.store(output, reading).ok()
            })
            .await
            .ok()
            .flatten();
            reply.send(saved).await;
        })
    });
    let store = storage.start().await;
    let mut supervisor = app.new_actor::<Supervisor>();
    supervisor.mutate_on::<Reading>(move |_, ctx| {
        let reply = ctx.reply_envelope();
        let reading = ctx.message().clone();
        let storage = store.clone();
        let dashboard = dashboard.clone();
        Reply::pending(async move {
            let saved = storage.ask(Save(reading.clone())).await.ok().flatten();
            if saved.is_some_and(|r| !r.repeated) {
                dashboard.send(Display(reading)).await;
            }
            reply.send(saved).await;
        })
    });
    supervisor.start().await
}

async fn serve(
    socket: Async<UdpSocket>,
    mut link: Transport,
    supervisor: ActorHandle,
) -> anyhow::Result<()> {
    let mut buf = [0; size_of::<Packet>() + 1];
    let mut output = [0; size_of::<Packet>()];
    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        let Ok((call, sample)) = link.receive(&mut buf[..n]) else {
            continue;
        };
        let receipt = supervisor
            .ask(Reading {
                session: call.route().session(),
                sample,
            })
            .await?
            .context("unable to persist a contiguous reading")?;
        // Lose one reply after the sync. The retry must not append another row.
        if sample.sequence == 1 && !receipt.repeated {
            continue;
        }
        let bytes = link.answer(call, receipt.decision, &mut output)?;
        socket.send_to(bytes, peer).await?;
        if receipt.complete {
            return Ok(());
        }
    }
}

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let address = args
        .next()
        .context("bind IPv4 address required")?
        .parse::<Ipv4Addr>()?;
    ensure!(!address.is_unspecified(), "bind a specific local address");
    let target = args.next().context("new readings file required")?;
    let socket = Async::<UdpSocket>::bind((address, 0))?;
    let mut key = Zeroizing::new([0u8; 32]);
    io::stdin().read_exact(&mut key[..])?;
    let channel = Transport::gateway(&key);
    drop(key);
    let mut file = File::create_new(target)?;
    writeln!(
        file,
        "sequence,session,celsius,limit,alarm,rssi_dbm,dropped"
    )?;
    let mut app = ActonApp::launch_async().await;
    let supervisor = actors(&mut app, file).await;
    println!("READY {}", socket.get_ref().local_addr()?.port());
    io::stdout().flush()?;
    let result =
        runtime::time::timeout(Duration::from_secs(90), serve(socket, channel, supervisor)).await;
    app.shutdown_all().await?;
    result??;
    println!("PASS retried, disconnected, sampled offline and reconnected");
    Ok(())
}
