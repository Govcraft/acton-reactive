use crate::{Backlog, Observation};
use acton_core::{
    Actor, ActorHandle, Control, Mailbox,
    executor::{Scheduler, Task},
};
use core::{
    cell::RefCell,
    future::{Future, ready},
    pin::pin,
};

/// An input from the board clock. Signal strength is absent while offline.
pub enum Tick {
    Sample(Option<i8>),
    Idle,
    Stop,
}

struct Sensor<'a> {
    sequence: u32,
    threshold: ActorHandle<'a, Observation, 2>,
}

impl Actor for Sensor<'_> {
    type Message = (Option<i8>, u8);

    async fn handle(&mut self, (signal, limit): Self::Message) -> Control {
        // Reproducible thermal stimulus, alongside the measured radio signal.
        const CELSIUS: [u8; 6] = [24, 29, 31, 26, 32, 27];
        let degrees = CELSIUS[self.sequence as usize % CELSIUS.len()];
        let Some(sequence) = self.sequence.checked_add(1) else {
            return Control::Stop;
        };
        self.sequence = sequence;
        let sample = Observation {
            sequence,
            degrees,
            limit,
            alarm: false,
            signal,
            dropped: 0,
        };
        if self.threshold.send(sample).await.is_ok() {
            Control::Continue
        } else {
            Control::Stop
        }
    }
}

struct Threshold<'a>(ActorHandle<'a, Observation, 2>);

impl Actor for Threshold<'_> {
    type Message = Observation;

    async fn handle(&mut self, mut sample: Observation) -> Control {
        sample.alarm = sample.degrees >= sample.limit;
        if self.0.send(sample).await.is_ok() {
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

impl<F: FnMut(Observation)> Actor for Indicator<'_, F> {
    type Message = Observation;

    fn handle(&mut self, sample: Observation) -> impl Future<Output = Control> {
        (self.set)(sample);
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
    set: impl FnMut(Observation),
) {
    let backlog = RefCell::new(Backlog::default());
    let sensors = Mailbox::<_, 2>::new();
    let limits = Mailbox::new();
    let indicators = Mailbox::new();
    let (input, samples) = sensors.open().unwrap();
    let (threshold, readings) = limits.open().unwrap();
    let (display, alarms) = indicators.open().unwrap();
    let mut sensor = Sensor {
        sequence: 0,
        threshold,
    };
    let mut monitor = Threshold(display);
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
        match tick(&mut pending) {
            Tick::Sample(signal) => input.try_send((signal, pending.limit())).unwrap(),
            Tick::Idle => {}
            Tick::Stop => return,
        }
    }
}
