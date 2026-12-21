//! A single-session dashboard. One ephemeral channel key arrives on stdin.
#![forbid(unsafe_code)]

mod control;

use acton_monitor::{
    ADJUSTED, Check, Decision, Execution, Incoming, NORMAL, Observation, Packet, THERMOSTAT,
    Transport,
};
use acton_reactive::{
    distributed::DeviceGateway,
    portable::{
        link::{Frame, MAX_FRAME_LEN},
        routing::Error as RoutingError,
    },
    prelude::*,
};
use anyhow::{Context, ensure};
use async_io::Async;
use control::{Confirmation, SetLimit};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{Ipv4Addr, UdpSocket},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};
use zeroize::Zeroizing;

#[acton_actor]
struct Thermostat;

#[acton_message]
struct Evaluate(Check);

impl Request for Evaluate {
    type Response = bool;
}

// The authenticated device can ask exactly one hosted operation. Record the
// sequence and actual decision in the handler, independently of telemetry.
async fn thermostat(app: &mut ActorRuntime) -> anyhow::Result<DeviceGateway> {
    let mut actor = app.new_actor::<Thermostat>();
    actor.act_on::<Evaluate>(|_, ctx| {
        let check = ctx.message().0;
        let alarm = check.alarm();
        println!(
            "CHECK {} {} {} {}",
            check.sequence,
            check.degrees,
            check.limit,
            u8::from(alarm)
        );
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(alarm).await })
    });
    let handle = actor.start().await;
    let mut gateway = DeviceGateway::new();
    gateway.register::<Check, _, _>(THERMOSTAT, move |request| {
        let target = handle.clone();
        async move {
            target
                .ask_with_timeout(Evaluate(request), Duration::from_millis(100))
                .await
                .map_err(|error| match error {
                    AskError::TimedOut { .. } => RoutingError::Timeout,
                    _ => RoutingError::Unavailable,
                })
        }
    })?;
    Ok(gateway)
}

#[acton_actor]
struct Dashboard;

#[acton_actor]
struct Supervisor {
    requested: Option<u8>,
    applied: Arc<OnceLock<u32>>,
}

impl Supervisor {
    fn configure(&mut self, limit: u8) -> Confirmation {
        // Every four consecutive samples must exercise both alarm states.
        if !(27..=29).contains(&limit) || self.requested.is_some_and(|prior| prior != limit) {
            return Confirmation::Rejected;
        }
        self.requested = Some(limit);
        self.applied
            .get()
            .copied()
            .map_or(Confirmation::Pending, Confirmation::Applied)
    }
}

#[acton_actor]
struct Storage;

#[acton_message]
struct Reading {
    session: u32,
    sample: Observation,
}

#[acton_message]
struct Save(Reading, Option<u8>);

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
    fn store(
        &mut self,
        file: &mut File,
        value: Reading,
        target: Option<u8>,
    ) -> anyhow::Result<Receipt> {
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
            if value.session > session && Some(sample.limit) == target {
                if sample.signal.is_none() {
                    self.offline += 1;
                    self.hot |= sample.alarm;
                    self.cool |= !sample.alarm;
                } else {
                    recovered = self.offline >= 4 && self.hot && self.cool;
                }
            }
        } else if sample.signal.is_some()
            && Some(sample.limit) == target
            && self
                .last
                .as_ref()
                .is_some_and(|(_, prior)| Some(prior.decision.limit) == target)
        {
            self.paused = Some(value.session);
            disconnect = true;
        }
        let receipt = Receipt {
            decision: Decision {
                limit: target.unwrap_or(NORMAL),
                disconnect,
            },
            repeated: false,
            complete: recovered && self.retried,
        };
        writeln!(
            file,
            "{},{},{},{},{},{},{},{}",
            sample.sequence,
            value.session,
            sample.degrees,
            sample.limit,
            u8::from(sample.alarm),
            sample
                .signal
                .map_or_else(|| "offline".into(), |v| v.to_string()),
            sample.dropped,
            match sample.execution {
                Execution::Board => "board",
                Execution::Gateway => "gateway",
            }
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
        let Save(reading, target) = ctx.message().clone();
        let journal = journal.clone();
        Reply::pending(async move {
            let saved = runtime::task::spawn_blocking(move || {
                let mut lock = journal.lock().ok()?;
                let (progress, output) = &mut *lock;
                progress.store(output, reading, target).ok()
            })
            .await
            .ok()
            .flatten();
            reply.send(saved).await;
        })
    });
    let store = storage.start().await;
    let mut supervisor = app.new_actor::<Supervisor>();
    supervisor.mutate_on::<SetLimit>(|actor, ctx| {
        let status = actor.model.configure(ctx.message().0);
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(status).await })
    });
    supervisor.mutate_on::<Reading>(move |actor, ctx| {
        let target = actor.model.requested;
        let applied = actor.model.applied.clone();
        let reply = ctx.reply_envelope();
        let reading = ctx.message().clone();
        let storage = store.clone();
        let dashboard = dashboard.clone();
        Reply::pending(async move {
            let saved = storage
                .ask(Save(reading.clone(), target))
                .await
                .ok()
                .flatten();
            // Only the first online observation of the new threshold triggers
            // the disconnect. The CSV sync has already completed.
            if saved.is_some_and(|r| r.decision.disconnect) {
                let _ = applied.set(reading.sample.sequence);
            }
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
    mut gateway: DeviceGateway,
    supervisor: ActorHandle,
) -> anyhow::Result<()> {
    let mut buf = [0; size_of::<Packet>() + 1];
    let mut output = [0; size_of::<Packet>()];
    loop {
        let (n, peer) = socket.recv_from(&mut buf).await?;
        let Ok(incoming) = link.receive_packet(&mut buf[..n]) else {
            continue;
        };
        let (call, sample) = match incoming {
            Incoming::Reading(call, sample) => (call, sample),
            Incoming::Rpc(call) => {
                let mut bytes = [0; MAX_FRAME_LEN];
                let Ok(n) = gateway.exchange(call, &mut bytes).await else {
                    continue;
                };
                let packet = link.seal_rpc(Frame::decode(&bytes[..n])?, &mut output)?;
                socket.send_to(packet, peer).await?;
                continue;
            }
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

async fn run(app: &mut ActorRuntime, args: &[String]) -> anyhow::Result<()> {
    if let [command, gateway, name, directory, limit] = args
        && command == "set"
    {
        return control::adjust(app, gateway, name, directory, limit.parse()?).await;
    }
    let [ip, target, options @ ..] = args else {
        anyhow::bail!(
            "usage: monitor-host IP CSV [--control BIND DIR] | set GATEWAY NAME DIR LIMIT"
        );
    };
    let control = match options {
        [] => None,
        [flag, bind, dir] if flag == "--control" => Some((bind, dir)),
        _ => anyhow::bail!("expected --control BIND DIR"),
    };
    let address = ip.parse::<Ipv4Addr>()?;
    ensure!(!address.is_unspecified(), "bind a specific local address");
    let socket = Async::<UdpSocket>::bind((address, 0))?;
    let mut key = Zeroizing::new([0u8; 32]);
    io::stdin().read_exact(&mut key[..])?;
    let channel = Transport::gateway(&key);
    drop(key);
    let mut file = File::create_new(target)?;
    writeln!(
        file,
        "sequence,session,celsius,limit,alarm,rssi_dbm,dropped,execution"
    )?;
    let supervisor = actors(app, file).await;
    let gateway = thermostat(app).await?;
    let port = socket.get_ref().local_addr()?.port();
    let listener = control
        .map(|(bind, directory)| control::publish(app, supervisor.clone(), bind, directory))
        .transpose()?;
    if let Some(node) = &listener {
        println!("READY {port} {}", node.local_addr());
    } else {
        supervisor.ask(SetLimit(ADJUSTED)).await?;
        println!("READY {port}");
    }
    io::stdout().flush()?;
    runtime::time::timeout(
        Duration::from_secs(90),
        serve(socket, channel, gateway, supervisor),
    )
    .await??;
    if let Some(node) = listener {
        node.shutdown().await;
    }
    println!("PASS retried, disconnected, sampled offline and reconnected");
    Ok(())
}

#[acton_main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    let mut app = ActonApp::launch_async().await;
    let result = run(&mut app, &std::env::args().skip(1).collect::<Vec<_>>()).await;
    app.shutdown_all().await?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_limit_cannot_claim_an_existing_confirmation() {
        let mut monitor = Supervisor::default();
        assert!(matches!(monitor.configure(NORMAL), Confirmation::Rejected));
        assert!(matches!(monitor.configure(27), Confirmation::Pending));
        assert!(matches!(monitor.configure(29), Confirmation::Rejected));
        monitor.applied.set(9).unwrap();
        assert!(matches!(monitor.configure(27), Confirmation::Applied(9)));
        assert!(matches!(monitor.configure(29), Confirmation::Rejected));
    }
}
