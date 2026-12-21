//! The same three futures run directly on Acton, including on bare metal.

use core::pin::pin;

use acton_core::executor::{Scheduler, Task};

use super::model::{self, Report};

fn exercise() -> Option<Report> {
    static SCHEDULER: Scheduler<3> = Scheduler::new();
    let pipeline = model::prepare()?;
    let mut client = pin!(Task::new(pipeline.client));
    let mut sensor = pin!(Task::new(pipeline.sensor));
    let mut monitor = pin!(Task::new(pipeline.monitor));
    {
        let mut runner = SCHEDULER.try_start().ok()?;
        // The client starts with a full inbox and must yield to the sensor.
        runner.spawn(client.as_mut()).ok()?;
        runner.spawn(sensor.as_mut()).ok()?;
        runner.spawn(monitor.as_mut()).ok()?;
        // This workload has no external inputs. Idle would mean a lost wake.
        runner.run().ok()?;
    }
    model::finish(
        client.as_mut().take_output()?,
        sensor.as_mut().take_output()?,
        monitor.as_mut().take_output()?,
    )
}

pub fn exercise_twice() -> Option<Report> {
    let first = exercise()?;
    let second = exercise()?;
    (first == second).then_some(second)
}
