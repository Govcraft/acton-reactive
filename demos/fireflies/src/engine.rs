//! The actors behind the meadow.
//!
//! Each cell holds one [`Firefly`]. A colony actor supervises the fireflies
//! of its square and restarts them the way its band of the meadow says. A
//! restarted firefly is a new actor with a new handle, so one `Keeper`
//! tracks which handle lives in each cell and introduces neighbours to
//! each other.

use crate::meadow::{Care, Meadow};
use crate::rhythm::{answer, Dice, Tempo};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use acton_reactive::runtime::time::Instant;
use std::collections::BTreeMap;
use std::error::Error;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Why the meadow stopped.
pub type Trouble = Box<dyn Error + Send + Sync>;

/// Something an onlooker can see happen in the meadow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sighting {
    /// The firefly of this cell started, for the first time or again, and
    /// the keeper has introduced it to its neighbours.
    Born(u32),
    /// The firefly of this cell stopped.
    Died(u32),
    /// This firefly flashed because its own timer ran out.
    Led(u32),
    /// This firefly flashed because a neighbour did.
    Followed(u32),
    /// Every cell has had its first firefly. Carries their number.
    Planted(u32),
}

impl Sighting {
    /// One word for a page: the kind in the top four bits and the cell
    /// or count below them.
    pub const fn packed(self) -> u32 {
        let (kind, value) = match self {
            Self::Born(cell) => (1, cell),
            Self::Died(cell) => (2, cell),
            Self::Led(cell) => (3, cell),
            Self::Followed(cell) => (4, cell),
            Self::Planted(count) => (5, count),
        };
        kind << 28 | value & 0x0fff_ffff
    }
}

/// What the actors report to whoever is looking.
#[derive(Clone, Debug)]
pub struct Watch {
    sightings: UnboundedSender<Sighting>,
    handled: Arc<AtomicU32>,
}

impl Watch {
    /// A watch and the stream of sightings it feeds.
    pub fn new() -> (Self, UnboundedReceiver<Sighting>) {
        let (sightings, seen) = unbounded_channel();
        let handled = Arc::new(AtomicU32::new(0));
        (Self { sightings, handled }, seen)
    }

    /// The number of messages the actors have handled, wrapping at
    /// `u32::MAX`.
    pub fn handled(&self) -> u32 {
        self.handled.load(Ordering::Relaxed)
    }

    fn report(&self, sighting: Sighting) {
        // An onlooker that has left is no reason to stop flashing.
        self.sightings.send(sighting).ok();
    }

    fn count(&self) {
        self.handled.fetch_add(1, Ordering::Relaxed);
    }
}

/// Something the onlooker asks of the meadow.
#[derive(Clone, Debug, PartialEq)]
pub enum Order {
    /// Stop the fireflies of these cells. Their colonies restart them.
    Swat(Vec<u32>),
    /// Make the firefly of this cell flash now.
    Spark(u32),
    /// Change the tempo of every firefly.
    Retune(Tempo),
    /// Ask the firefly of this cell to describe itself.
    Inspect(u32),
}

/// A firefly's answer to [`Order::Inspect`].
#[acton_message]
#[derive(PartialEq, Eq)]
pub struct Portrait {
    /// The cell it lives in.
    pub cell: u32,
    /// How many fireflies lived in this cell before it.
    pub life: u32,
    /// Its flashes so far.
    pub flashes: u32,
    /// How many of those its own timer started.
    pub led: u32,
    /// How many neighbours it has been introduced to.
    pub neighbours: u32,
    /// Its full actor name.
    pub name: String,
}

#[acton_actor]
struct Firefly {
    cell: u32,
    life: u32,
    meadow: Meadow,
    tempo: Tempo,
    dice: Dice,
    // Its lifelong pace, from -1 for the quickest to 1 for the slowest.
    quirk: f64,
    neighbours: BTreeMap<u32, ActorHandle>,
    // Until then it ignores its neighbours.
    rested_at: Option<Instant>,
    flashes: u32,
    led: u32,
    // The armed flash: when it is due, the timer that delivers it and
    // whether a neighbour set it off.
    due: Option<Instant>,
    timer: Option<ScheduledSend>,
    answering: bool,
    // Tells the armed flash from one that was replaced after its timer
    // had already fired.
    beat: u32,
}

/// The timer of a firefly ran out.
#[acton_message]
struct Glow {
    beat: u32,
}

/// A neighbour flashed.
#[acton_message]
struct Flash {
    from: u32,
}

/// The onlooker wants a flash now.
#[acton_message]
struct Spark;

#[acton_message]
struct Describe;

impl Request for Describe {
    type Response = Portrait;
}

/// The keeper's first words to a firefly.
#[acton_message]
struct Welcome {
    tempo: Tempo,
    neighbours: Vec<(u32, ActorHandle)>,
}

/// A firefly started next door.
#[acton_message]
struct Neighbour {
    cell: u32,
    handle: ActorHandle,
}

/// A firefly started and tells the keeper its handle.
#[acton_message]
struct Arrived {
    cell: u32,
    handle: ActorHandle,
}

/// A new tempo. The keeper is asked first, then every firefly hears it
/// from the broker.
#[acton_message]
struct Retune(Tempo);

#[acton_message]
struct Retuned;

impl Request for Retune {
    type Response = Retuned;
}

#[acton_message]
struct Swat(Vec<u32>);

#[acton_message]
struct Find(u32);

#[acton_message]
struct Found(Option<ActorHandle>);

impl Request for Find {
    type Response = Found;
}

#[acton_actor]
struct Keeper {
    meadow: Meadow,
    tempo: Tempo,
    fireflies: BTreeMap<u32, ActorHandle>,
    planted: bool,
}

/// A swatted firefly stays dark this long before its colony restarts it.
/// The limit is far above what a pointer can do, so no colony gives up.
const PATIENCE: RestartLimiterConfig = RestartLimiterConfig {
    enabled: true,
    max_restarts: 1_000_000,
    window_secs: 1,
    initial_backoff_ms: 900,
    max_backoff_ms: 900,
    backoff_multiplier: 1.0,
};

const fn strategy(care: Care) -> SupervisionStrategy {
    match care {
        Care::OneForOne => SupervisionStrategy::OneForOne,
        Care::OneForAll => SupervisionStrategy::OneForAll,
        Care::RestForOne => SupervisionStrategy::RestForOne,
    }
}

/// Replaces the armed flash with one that is due after `wait`.
fn arm(actor: &mut ManagedActor<Started, Firefly>, wait: Duration, answering: bool) {
    let beat = actor.model.beat.wrapping_add(1);
    let timer = actor.handle().send_after(Glow { beat }, wait);
    let model = &mut actor.model;
    if let Some(replaced) = model.timer.replace(timer) {
        replaced.cancel();
    }
    model.beat = beat;
    model.due = Some(Instant::now() + wait);
    model.answering = answering;
}

/// Records a flash, arms the next one and returns the neighbours to tell.
fn flash(
    actor: &mut ManagedActor<Started, Firefly>,
    watch: &Watch,
    led: bool,
) -> (u32, Vec<ActorHandle>) {
    let model = &mut actor.model;
    model.rested_at = Some(Instant::now() + model.tempo.rest_time());
    model.flashes = model.flashes.saturating_add(1);
    model.led = model.led.saturating_add(u32::from(led));
    let (cell, wait) = (model.cell, model.tempo.wait(model.quirk));
    let neighbours = model.neighbours.values().cloned().collect();
    watch.report(if led {
        Sighting::Led(cell)
    } else {
        Sighting::Followed(cell)
    });
    arm(actor, wait, false);
    (cell, neighbours)
}

async fn tell(neighbours: Vec<ActorHandle>, from: u32) {
    for neighbour in neighbours {
        // A neighbour that has died since simply misses this flash.
        neighbour.send(Flash { from }).await;
    }
}

/// How to build the firefly of one cell, each time its colony starts it.
fn blueprint(
    cell: u32,
    meadow: Meadow,
    seed: u32,
    keeper: ActorHandle,
    watch: Watch,
) -> impl Fn(&mut ManagedActor<Idle, Firefly>) + Send + Sync + 'static {
    let lives = AtomicU32::new(0);
    move |firefly| {
        let life = lives.fetch_add(1, Ordering::Relaxed);
        firefly.model.cell = cell;
        firefly.model.life = life;
        firefly.model.meadow = meadow;
        let lineage = u64::from(seed) << 32 | u64::from(cell);
        let mut dice = Dice::new(lineage.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ u64::from(life));
        firefly.model.quirk = dice.swing();
        firefly.model.dice = dice;

        announce(firefly, cell, &keeper, &watch);
        meet(firefly, &watch);
        shine(firefly, &watch);
        attend(firefly, &watch);
    }
}

/// Tells the keeper the handle of a firefly that started and reports its
/// stop.
fn announce(
    firefly: &mut ManagedActor<Idle, Firefly>,
    cell: u32,
    keeper: &ActorHandle,
    watch: &Watch,
) {
    let keeper = keeper.clone();
    firefly.after_start(move |actor| {
        let (me, keeper) = (actor.handle().clone(), keeper.clone());
        async move {
            // Subscribing before announcing means the broker hears of
            // this firefly before any tempo that follows its welcome.
            me.subscribe::<Retune>().await;
            keeper
                .send(Arrived {
                    cell,
                    handle: me.clone(),
                })
                .await;
        }
    });
    let report = watch.clone();
    firefly.after_stop(move |_| {
        report.report(Sighting::Died(cell));
        async {}
    });
}

/// Learns the tempo and the neighbours from the keeper.
fn meet(firefly: &mut ManagedActor<Idle, Firefly>, watch: &Watch) {
    let count = watch.clone();
    firefly.mutate_on::<Welcome>(move |actor, ctx| {
        count.count();
        let welcome = ctx.message();
        actor.model.tempo = welcome.tempo;
        actor
            .model
            .neighbours
            .extend(welcome.neighbours.iter().cloned());
        let model = &mut actor.model;
        let waking = model.tempo.wake(model.quirk, &mut model.dice);
        model.rested_at = Some(Instant::now() + waking.rest_left);
        arm(actor, waking.first_flash, false);
        Reply::ready()
    });
    let count = watch.clone();
    firefly.mutate_on::<Neighbour>(move |actor, ctx| {
        count.count();
        let neighbour = ctx.message();
        actor
            .model
            .neighbours
            .insert(neighbour.cell, neighbour.handle.clone());
        Reply::ready()
    });
}

/// Flashes on its own timer, on request, or shortly after a neighbour.
fn shine(firefly: &mut ManagedActor<Idle, Firefly>, watch: &Watch) {
    let report = watch.clone();
    firefly.mutate_on::<Glow>(move |actor, ctx| {
        report.count();
        if ctx.message().beat != actor.model.beat {
            return Reply::ready();
        }
        let led = !actor.model.answering;
        let (from, neighbours) = flash(actor, &report, led);
        Reply::pending(tell(neighbours, from))
    });
    let report = watch.clone();
    firefly.mutate_on::<Spark>(move |actor, _| {
        report.count();
        let (from, neighbours) = flash(actor, &report, true);
        Reply::pending(tell(neighbours, from))
    });
    let count = watch.clone();
    firefly.mutate_on::<Flash>(move |actor, ctx| {
        count.count();
        let now = Instant::now();
        let model = &mut actor.model;
        // Before its welcome a firefly has no timer to pull forward.
        let Some(due) = model.due else {
            return Reply::ready();
        };
        let rest_left = model
            .rested_at
            .map_or(Duration::ZERO, |at| at.saturating_duration_since(now));
        let diagonal = model.meadow.diagonal(model.cell, ctx.message().from);
        let reaction = model.tempo.reaction_to(&mut model.dice, diagonal);
        let until = due.saturating_duration_since(now);
        if let Some(wait) = answer(rest_left, until, reaction) {
            arm(actor, wait, true);
        }
        Reply::ready()
    });
}

/// Follows a new tempo and describes itself when asked.
fn attend(firefly: &mut ManagedActor<Idle, Firefly>, watch: &Watch) {
    let count = watch.clone();
    firefly.mutate_on::<Retune>(move |actor, ctx| {
        count.count();
        let model = &mut actor.model;
        model.tempo = ctx.message().0;
        let until = model
            .due
            .map(|due| due.saturating_duration_since(Instant::now()));
        let sooner =
            until.and_then(|until| model.tempo.catch_up(until, model.quirk, &mut model.dice));
        if let Some(wait) = sooner {
            arm(actor, wait, false);
        }
        Reply::ready()
    });
    let count = watch.clone();
    firefly.mutate_on::<Describe>(move |actor, ctx| {
        count.count();
        let model = &actor.model;
        let portrait = Portrait {
            cell: model.cell,
            life: model.life,
            flashes: model.flashes,
            led: model.led,
            neighbours: u32::try_from(model.neighbours.len()).unwrap_or(u32::MAX),
            name: actor.handle().id().to_string(),
        };
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(portrait).await })
    });
}

async fn keeper(
    app: &mut ActorRuntime,
    meadow: Meadow,
    tempo: Tempo,
    watch: &Watch,
) -> ActorHandle {
    let mut keeper = app.new_actor_with_name::<Keeper>("keeper".to_owned());
    keeper.model.meadow = meadow;
    keeper.model.tempo = tempo;

    let report = watch.clone();
    keeper.mutate_on::<Arrived>(move |actor, ctx| {
        report.count();
        let Arrived { cell, handle } = ctx.message().clone();
        let model = &mut actor.model;
        let neighbours: Vec<(u32, ActorHandle)> = model
            .meadow
            .neighbours(cell)
            .into_iter()
            .filter_map(|near| Some((near, model.fireflies.get(&near)?.clone())))
            .collect();
        model.fireflies.insert(cell, handle.clone());
        let count = u32::try_from(model.fireflies.len()).unwrap_or(u32::MAX);
        let complete = !model.planted && count == model.meadow.cells();
        model.planted |= complete;
        let (tempo, report) = (model.tempo, report.clone());
        Reply::pending(async move {
            for (_, neighbour) in &neighbours {
                let handle = handle.clone();
                neighbour.send(Neighbour { cell, handle }).await;
            }
            handle.send(Welcome { tempo, neighbours }).await;
            // Only now can the keeper find this firefly and its neighbours
            // reach it.
            report.report(Sighting::Born(cell));
            if complete {
                report.report(Sighting::Planted(count));
            }
        })
    });
    let count = watch.clone();
    keeper.mutate_on::<Swat>(move |actor, ctx| {
        count.count();
        for cell in &ctx.message().0 {
            if let Some(firefly) = actor.model.fireflies.get(cell).cloned() {
                // Stopping waits for the firefly to finish, and a firefly
                // that is already gone has nothing left to stop.
                drop(runtime::spawn(async move { firefly.stop().await.ok() }));
            }
        }
        Reply::ready()
    });
    let count = watch.clone();
    keeper.mutate_on::<Retune>(move |actor, ctx| {
        count.count();
        actor.model.tempo = ctx.message().0;
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(Retuned).await })
    });
    let count = watch.clone();
    keeper.mutate_on::<Find>(move |actor, ctx| {
        count.count();
        let found = Found(actor.model.fireflies.get(&ctx.message().0).cloned());
        let reply = ctx.reply_envelope();
        Reply::pending(async move { reply.send(found).await })
    });
    keeper.start().await
}

/// Starts the keeper, then every colony with its fireflies.
async fn plant(
    app: &mut ActorRuntime,
    meadow: Meadow,
    tempo: Tempo,
    seed: u32,
    watch: &Watch,
) -> Result<ActorHandle, Trouble> {
    let keeper = keeper(app, meadow, tempo, watch).await;
    for colony in 0..meadow.colonies() {
        let config = ActorConfig::new_with_name(format!("colony-{colony}"))?
            .with_supervision_strategy(strategy(meadow.care_of(colony)))
            .with_restart_limiter(PATIENCE);
        let supervisor = app.new_actor_with_config::<()>(config).start().await;
        // A colony starts its fireflies row by row, which is the order
        // that "rest for one" goes by.
        for cell in meadow.members(colony) {
            let name = format!("firefly-{cell}");
            let config =
                ActorConfig::for_supervised_child(name, supervisor.clone(), Some(app.broker()))?
                    .with_restart_limiter(PATIENCE);
            let build = blueprint(cell, meadow, seed, keeper.clone(), watch.clone());
            supervisor.supervise_with(app, config, build).await?;
        }
    }
    Ok(keeper)
}

/// Runs a meadow until the sender of `orders` is dropped, then shuts every
/// actor down.
///
/// # Errors
///
/// Fails when an actor cannot be started or the keeper stops answering.
pub async fn tend(
    meadow: Meadow,
    tempo: Tempo,
    seed: u32,
    watch: Watch,
    mut orders: UnboundedReceiver<Order>,
    portraits: UnboundedSender<Portrait>,
) -> Result<(), Trouble> {
    let mut app = ActonApp::launch_async().await;
    let keeper = plant(&mut app, meadow, tempo, seed, &watch).await?;
    let broker = app.broker();
    while let Some(order) = orders.recv().await {
        match order {
            Order::Swat(cells) => keeper.send(Swat(cells)).await,
            Order::Spark(cell) => {
                if let Found(Some(firefly)) = keeper.ask(Find(cell)).await? {
                    firefly.send(Spark).await;
                }
            }
            Order::Retune(tempo) => {
                // The keeper answers before the broadcast leaves, so a
                // firefly welcomed with the old tempo was subscribed in
                // time to hear the new one.
                keeper.ask(Retune(tempo)).await?;
                broker.broadcast(Retune(tempo)).await;
            }
            Order::Inspect(cell) => {
                let Found(found) = keeper.ask(Find(cell)).await?;
                let Some(firefly) = found else { continue };
                // A firefly that was swatted a moment ago cannot answer.
                if let Ok(portrait) = firefly
                    .ask_with_timeout(Describe, Duration::from_secs(1))
                    .await
                {
                    portraits.send(portrait).ok();
                }
            }
        }
    }
    app.shutdown_all().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::Sighting;

    #[test]
    fn a_packed_sighting_keeps_its_kind_and_its_cell_apart() {
        assert_eq!(Sighting::Born(0).packed(), 0x1000_0000);
        assert_eq!(Sighting::Died(7).packed(), 0x2000_0007);
        assert_eq!(Sighting::Led(4262).packed(), 0x3000_10a6);
        assert_eq!(Sighting::Followed(1).packed(), 0x4000_0001);
        assert_eq!(Sighting::Planted(4263).packed(), 0x5000_10a7);
        // A value too large for its field cannot change the kind.
        assert_eq!(Sighting::Born(u32::MAX).packed() >> 28, 1);
    }
}
