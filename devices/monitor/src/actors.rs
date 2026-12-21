use crate::{Backlog, Check, NORMAL, Observation, RadioCalls, THERMOSTAT};
use acton_core::{
    Actor, ActorHandle, Call, Control, Mailbox, ReplySlot,
    executor::{Scheduler, Task},
    routing::{ActorRef, Client, Error},
};
use core::{
    cell::{Cell, RefCell},
    future::{Future, ready},
    pin::pin,
};

/// An input from the board clock. Signal strength is absent while offline.
pub enum Tick {
    Sample(Option<i8>),
    Idle,
    Stop,
}

struct Threshold<'s>(&'s Cell<u32>);

impl<'s> Actor for Threshold<'s> {
    type Message = Call<'s, Check>;

    async fn handle(&mut self, call: Self::Message) -> Control {
        self.0.set(call.request.sequence);
        let _ = call.responder.reply(call.request.alarm());
        Control::Continue
    }
}

// Placement belongs to the deployment. The sensor asks for one boolean
// regardless of whether a mailbox or an authenticated radio answers it.
struct Thermostat<'a, 's> {
    target: ActorRef<'a, 's, Check, &'a RadioCalls>,
    local: &'a ActorHandle<'a, Call<'s, Check>, 1>,
    slot: &'s ReplySlot<bool>,
    radio: &'a RadioCalls,
    client: &'a Client<&'a RadioCalls>,
    session: u32,
    remote: bool,
}

impl Thermostat<'_, '_> {
    fn use_board(&mut self) {
        self.target.bind_local(self.local, self.slot);
        self.remote = false;
    }

    fn use_gateway(&mut self, session: u32) -> Result<(), Error> {
        if session != self.session {
            self.client.reconnect(session)?;
            self.session = session;
        }
        if !self.remote {
            self.target.bind_remote(self.client, THERMOSTAT)?;
            self.remote = true;
        }
        Ok(())
    }

    async fn ask(&mut self, check: Check) -> Result<bool, Error> {
        // The first applied limit proves the board has synchronized with
        // the gateway. Continue evaluating locally while offline.
        match self.radio.begin_check() {
            Some(session) if check.limit != NORMAL && self.use_gateway(session).is_ok() => {}
            _ => self.use_board(),
        }
        loop {
            match self.target.ask(check).await {
                // A missing reply doesn't establish whether the host ran.
                // Only this pure threshold check is safe to repeat locally.
                Err(_) if self.remote => self.use_board(),
                result => return result,
            }
        }
    }
}

/// Observed after the reply, using the sequence processed by the local
/// handler. This is independent of which placement was requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Execution {
    Board,
    Gateway,
}

struct Sensor<'a, 's> {
    sequence: u32,
    thermostat: Thermostat<'a, 's>,
    last_local: &'s Cell<u32>,
    indicator: ActorHandle<'a, (Observation, Execution), 2>,
}

impl Actor for Sensor<'_, '_> {
    type Message = (Option<i8>, u8);

    async fn handle(&mut self, (signal, limit): Self::Message) -> Control {
        // Reproducible thermal stimulus, alongside the measured radio signal.
        const CELSIUS: [u8; 6] = [24, 29, 31, 26, 32, 27];
        let degrees = CELSIUS[self.sequence as usize % CELSIUS.len()];
        let Some(sequence) = self.sequence.checked_add(1) else {
            return Control::Stop;
        };
        self.sequence = sequence;
        let check = Check {
            sequence,
            degrees,
            limit,
        };
        let Ok(alarm) = self.thermostat.ask(check).await else {
            return Control::Stop;
        };
        let sample = Observation {
            sequence,
            degrees,
            limit,
            alarm,
            signal,
            dropped: 0,
        };
        let execution = if self.last_local.get() == sequence {
            Execution::Board
        } else {
            Execution::Gateway
        };
        if self.indicator.send((sample, execution)).await.is_ok() {
            Control::Continue
        } else {
            Control::Stop
        }
    }
}

struct Indicator<'a, F> {
    set: F,
    backlog: &'a RefCell<Backlog>,
}

impl<F: FnMut(Observation, Execution)> Actor for Indicator<'_, F> {
    type Message = (Observation, Execution);

    fn handle(&mut self, (sample, execution): Self::Message) -> impl Future<Output = Control> {
        (self.set)(sample, execution);
        self.backlog.borrow_mut().record(sample);
        ready(Control::Continue)
    }
}

/// Poll the radio task and three mailboxes independently. The board owns
/// time and peripherals. It can keep sampling while association is pending.
pub fn drive(
    scheduler: &'static Scheduler<4>,
    radio: impl Future<Output = ()>,
    mut tick: impl FnMut(&mut Backlog) -> Tick,
    mut set: impl FnMut(Observation),
) {
    drive_routed(
        scheduler,
        radio,
        |queue, _| tick(queue),
        |sample, _| set(sample),
    );
}

/// Run the same monitor with a radio pump that can reach a host thermostat.
/// Advance the radio clock on every tick, including while disconnected.
pub fn drive_routed(
    scheduler: &'static Scheduler<4>,
    radio: impl Future<Output = ()>,
    mut tick: impl FnMut(&mut Backlog, &RadioCalls) -> Tick,
    set: impl FnMut(Observation, Execution),
) {
    let backlog = RefCell::new(Backlog::default());
    let calls = RadioCalls::default();
    let client = Client::new(&calls, 1).unwrap();
    let last_local = Cell::new(0);
    let slot = ReplySlot::new();
    let sensors = Mailbox::<_, 2>::new();
    let limits = Mailbox::new();
    let indicators = Mailbox::new();
    let (input, samples) = sensors.open().unwrap();
    let (threshold, readings) = limits.open().unwrap();
    let (display, alarms) = indicators.open().unwrap();
    let mut sensor = Sensor {
        sequence: 0,
        thermostat: Thermostat {
            target: ActorRef::local(&threshold, &slot),
            local: &threshold,
            slot: &slot,
            radio: &calls,
            client: &client,
            session: 1,
            remote: false,
        },
        last_local: &last_local,
        indicator: display,
    };
    let mut monitor = Threshold(&last_local);
    let mut led = Indicator {
        set,
        backlog: &backlog,
    };
    let mut sensor_task = pin!(Task::new(samples.run(&mut sensor)));
    let mut threshold_task = pin!(Task::new(readings.run(&mut monitor)));
    let mut led_task = pin!(Task::new(alarms.run(&mut led)));
    let mut radio_task = pin!(Task::new(radio));
    let mut runner = scheduler.try_start().unwrap();
    runner.spawn(sensor_task.as_mut()).unwrap();
    runner.spawn(threshold_task.as_mut()).unwrap();
    runner.spawn(led_task.as_mut()).unwrap();
    runner.spawn(radio_task.as_mut()).unwrap();
    loop {
        // Bound a turn even if the radio is continuously ready.
        for _ in 0..16 {
            if !runner.tick() {
                break;
            }
        }
        let mut pending = backlog.borrow_mut();
        match tick(&mut pending, &calls) {
            Tick::Sample(signal) => input.try_send((signal, pending.limit())).unwrap(),
            Tick::Idle => {}
            Tick::Stop => return,
        }
    }
}
