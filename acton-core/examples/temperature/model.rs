//! Device-independent application. Values are simulated whole degrees Celsius.

use acton_core::prelude::*;
use core::future::{ready, Future};

#[acton_message]
#[derive(Copy, Eq, PartialEq)]
pub struct Celsius(pub u8);

#[acton_message]
struct ReadReport;

impl Request for ReadReport {
    type Response = Report;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Report {
    pub samples: u8,
    pub alarms: u8,
    pub peak: Celsius,
}

// The request payload is cloneable. The enclosing command owns the unique
// responder and is intentionally move-only.
#[derive(Debug)]
enum Command {
    Sample(Celsius),
    Read(Call<'static, ReadReport>),
}

impl From<Call<'static, ReadReport>> for Command {
    fn from(call: Call<'static, ReadReport>) -> Self {
        Self::Read(call)
    }
}

#[acton_actor]
struct Threshold {
    samples: u8,
    alarms: u8,
    peak: u8,
    hot: bool,
}

impl Actor for Threshold {
    type Message = Command;

    fn handle(&mut self, message: Command) -> impl Future<Output = Control> {
        match message {
            Command::Sample(Celsius(value)) => {
                let hot = value >= 30;
                self.samples = self.samples.saturating_add(1);
                self.alarms = self.alarms.saturating_add(u8::from(hot && !self.hot));
                self.peak = self.peak.max(value);
                self.hot = hot;
            }
            Command::Read(call) => {
                let _ = call.responder.reply(Report {
                    samples: self.samples,
                    alarms: self.alarms,
                    peak: Celsius(self.peak),
                });
            }
        }
        ready(Control::Continue)
    }
}

#[acton_actor(no_default)]
struct Sensor {
    monitor: ActorHandle<'static, Command, 1>,
}

impl Actor for Sensor {
    type Message = Command;

    async fn handle(&mut self, message: Command) -> Control {
        // Forward the original responder. The monitor answers the caller
        // directly, in order after every reading it has already received.
        if self.monitor.send(message).await.is_err() {
            return Control::Stop;
        }
        Control::Continue
    }

    async fn after_stop(&mut self, _: Exit) {
        // Finish forwarding the admitted samples before closing the monitor.
        self.monitor.stop().await;
    }
}

pub const EXPECTED: Report = Report {
    samples: 6,
    alarms: 2,
    peak: Celsius(34),
};

pub struct Pipeline<C, S, M> {
    pub client: C,
    pub sensor: S,
    pub monitor: M,
}

pub fn prepare() -> Option<
    Pipeline<
        impl Future<Output = Option<Report>>,
        impl Future<Output = Exit>,
        impl Future<Output = Exit>,
    >,
> {
    static SENSOR: Mailbox<Command, 2> = Mailbox::new();
    static MONITOR: Mailbox<Command, 1> = Mailbox::new();
    static REPLY: ReplySlot<Report> = ReplySlot::new();

    let (handle, sensor_inbox) = SENSOR.open().ok()?;
    let (monitor, monitor_inbox) = MONITOR.open().ok()?;
    let mut sensor = Sensor { monitor };
    let mut threshold = Threshold::default();
    let budget = TurnBudget::new(2)?;

    // Make backpressure deterministic before any consumer starts.
    handle.try_send(Command::Sample(Celsius(21))).ok()?;
    handle.try_send(Command::Sample(Celsius(33))).ok()?;
    let Err(TrySendError::Full(third)) = handle.try_send(Command::Sample(Celsius(31))) else {
        return None;
    };
    let client = async move {
        handle.send(third).await.ok()?;
        for sample in [28, 34, 24] {
            handle.send(Command::Sample(Celsius(sample))).await.ok()?;
        }
        let report = handle.ask_in(ReadReport, &REPLY).await.ok();
        handle.stop().await;
        report
    };
    Some(Pipeline {
        client,
        sensor: async move { sensor_inbox.with_turn_budget(budget).run(&mut sensor).await },
        monitor: async move {
            monitor_inbox
                .with_turn_budget(budget)
                .run(&mut threshold)
                .await
        },
    })
}

pub const fn finish(
    report: Option<Report>,
    sensor_exit: Exit,
    monitor_exit: Exit,
) -> Option<Report> {
    if matches!((sensor_exit, monitor_exit), (Exit::Drained, Exit::Drained)) {
        report
    } else {
        None
    }
}
