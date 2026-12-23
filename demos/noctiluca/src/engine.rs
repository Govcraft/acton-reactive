//! The actors: the water, the grid, and the specks.
//!
//! The water solves its equations and says how it flows. The grid hears that
//! and tells every speck. A speck moves and leaves its way on a board that
//! the page reads. In a web page the water has a worker of its own, and each
//! other worker has a grid with its share of the specks. A speck is the
//! same wherever it runs, so none ever has to move to another worker.

use crate::dice::Dice;
use crate::flow::Flow;
use crate::speck::Speck;
use crate::water::{Stir, Water};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::UnboundedSender;
use core::sync::atomic::{AtomicU32, Ordering};
use core::time::Duration;
use std::sync::Arc;

/// The longest step the water takes at once.
const STEP: Duration = Duration::from_micros(62_500);

/// Tells a grid, and then each speck, how the water flows from now on.
#[derive(Clone, Debug)]
struct Flowing(Arc<Flow>);

/// Asks the water to go on for a while, after these pushes.
#[derive(Clone, Debug)]
struct Onward {
    stirs: Vec<Stir>,
    time: Duration,
}

/// Where the specks leave the ways they take, four words for each.
#[derive(Debug)]
pub struct Board {
    words: Vec<AtomicU32>,
    landed: AtomicU32,
    handled: AtomicU32,
}

impl Board {
    fn new(specks: u32) -> Self {
        let words = usize::try_from(specks).unwrap_or(0) * 4;
        Self {
            words: (0..words).map(|_| AtomicU32::new(0)).collect(),
            landed: AtomicU32::new(0),
            handled: AtomicU32::new(0),
        }
    }

    fn write(&self, number: u32, leg: [u32; 4]) {
        let first = usize::try_from(number)
            .unwrap_or(usize::MAX)
            .saturating_mul(4);
        for (place, word) in self.words.iter().skip(first).zip(leg) {
            place.store(word, Ordering::Relaxed);
        }
        self.landed.fetch_add(1, Ordering::Release);
        self.handled.fetch_add(1, Ordering::Relaxed);
    }

    /// The new ways of all the specks, once each of them has left one.
    pub fn read(&self) -> Option<Vec<u32>> {
        let landed = self.landed.load(Ordering::Acquire);
        if usize::try_from(landed).ok()? * 4 < self.words.len() || landed == 0 {
            return None;
        }
        self.landed.store(0, Ordering::Relaxed);
        let word = |word: &AtomicU32| word.load(Ordering::Relaxed);
        Some(self.words.iter().map(word).collect())
    }

    /// Messages handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.handled.load(Ordering::Relaxed)
    }
}

/// A speck of the sea.
#[derive(Debug, Default)]
struct Drifter {
    speck: Speck,
    number: u32,
    board: Option<Arc<Board>>,
}

/// What every speck does. They share one table of handlers.
fn habits() -> Behavior<Drifter> {
    Behavior::new(|drifter: &mut ManagedActor<Idle, Drifter>| {
        drifter.mutate_on_sync::<Flowing>(|drifter, ctx| {
            let model = &mut drifter.model;
            let leg = model.speck.ride(&ctx.message().0);
            if let Some(board) = &model.board {
                board.write(model.number, leg.packed());
            }
        });
    })
}

/// The grid: it knows the specks and tells them how the water flows.
#[derive(Debug, Default)]
struct Grid {
    specks: Arc<[ActorHandle]>,
}

/// One grid with its specks.
#[derive(Clone, Debug)]
pub struct Reach {
    grid: ActorHandle,
    board: Arc<Board>,
}

impl Reach {
    /// Starts so many specks, scattered over the whole sea, and the grid that
    /// tells them how the water flows.
    pub async fn open(app: &mut ActorRuntime, specks: u32, seed: u64) -> Self {
        let board = Arc::new(Board::new(specks));
        let (habits, mut dice) = (habits(), Dice::new(seed));
        let mut handles = Vec::with_capacity(usize::try_from(specks).unwrap_or(0));
        for number in 0..specks {
            let mut drifter = app.new_actor::<Drifter>();
            drifter.model = Drifter {
                speck: Speck {
                    at: [dice.roll(), dice.roll()],
                    ..Speck::default()
                },
                number,
                board: Some(Arc::clone(&board)),
            };
            drifter.follow(&habits);
            handles.push(drifter.start().await);
        }
        let mut grid = app.new_actor::<Grid>();
        grid.model.specks = handles.into();
        let count = Arc::clone(&board);
        grid.mutate_on::<Flowing>(move |grid, ctx| {
            count.handled.fetch_add(1, Ordering::Relaxed);
            let (specks, flowing) = (Arc::clone(&grid.model.specks), ctx.message().clone());
            Reply::pending(async move {
                for speck in specks.iter() {
                    speck.send(flowing.clone()).await;
                }
            })
        });
        Self {
            grid: grid.start().await,
            board,
        }
    }

    /// Tells the grid how the water flows from now on.
    pub async fn carry(&self, flow: Flow) {
        self.grid.send(Flowing(Arc::new(flow))).await;
    }

    /// Where its specks say which ways they take.
    pub fn board(&self) -> Arc<Board> {
        Arc::clone(&self.board)
    }
}

/// The water as an actor.
#[derive(Debug, Default)]
struct Sea {
    water: Option<Water>,
}

/// The one who solves the equations.
#[derive(Clone, Debug)]
pub struct Basin(ActorHandle);

impl Basin {
    /// Starts the actor that is the water. It says how it flows after every
    /// step, as the speeds at all its points.
    pub async fn open(
        app: &mut ActorRuntime,
        water: Water,
        says: UnboundedSender<Vec<f32>>,
    ) -> Self {
        let mut sea = app.new_actor::<Sea>();
        sea.model.water = Some(water);
        sea.mutate_on_sync::<Onward>(move |sea, ctx| {
            let Some(water) = &mut sea.model.water else {
                return;
            };
            let Onward { stirs, time } = ctx.message();
            for stir in stirs {
                water.stir(stir);
            }
            // Short steps follow the eddies better than a long one.
            let steps = time.as_micros().div_ceil(STEP.as_micros()).max(1);
            let steps = u32::try_from(steps).unwrap_or(u32::MAX);
            for _ in 0..steps {
                water.flow(*time / steps);
            }
            says.send(water.speeds().flatten().collect()).ok();
        });
        Self(sea.start().await)
    }

    /// Lets the water flow on for a while, after these pushes.
    pub async fn onward(&self, stirs: Vec<Stir>, time: Duration) {
        self.0.send(Onward { stirs, time }).await;
    }
}

#[cfg(test)]
mod tests {
    use super::{Basin, Reach};
    use crate::flow::Flow;
    use crate::water::{Climate, Stir, Water};
    use acton_reactive::prelude::*;
    use acton_reactive::runtime::mpsc::unbounded_channel;
    use acton_reactive::runtime::task::yield_now;
    use acton_test::prelude::*;
    use core::time::Duration;

    const BEAT: Duration = Duration::from_millis(125);

    async fn legs(reach: &Reach) -> Vec<u32> {
        loop {
            if let Some(legs) = reach.board().read() {
                return legs;
            }
            yield_now().await;
        }
    }

    #[acton_test]
    async fn every_speck_hears_of_every_flow_and_none_is_lost() {
        let mut app = ActonApp::launch_async().await;
        let reach = Reach::open(&mut app, 500, 4).await;
        let mut last = Vec::new();
        for round in 1..=6 {
            let flow = Flow::new((4, 4), 1.0, vec![[0.1, 0.0]; 16], BEAT).expect("it fits");
            reach.carry(flow).await;
            let ways = legs(&reach).await;
            assert_eq!(ways.len(), 2000);
            assert_eq!(reach.board().handled(), round * 501);
            let moved = ways.iter().zip(&last).step_by(4).filter(|(a, b)| a != b);
            assert_eq!(moved.count(), last.len() / 4, "each of them drifts");
            last = ways;
        }
        app.shutdown_all().await.expect("it stops");
    }

    #[acton_test]
    async fn the_water_says_how_it_flows_after_a_push() {
        let mut app = ActonApp::launch_async().await;
        let (says, mut flows) = unbounded_channel();
        let calm = Climate {
            wind: 0.0,
            ..Climate::default()
        };
        let basin = Basin::open(&mut app, Water::new(32, 16, 2.0, calm, 1), says).await;
        basin.onward(Vec::new(), BEAT).await;
        let still = flows.recv().await.expect("it flows");
        assert_eq!(still, vec![0.0; 1024]);
        let stir = Stir {
            at: [0.5, 0.5],
            push: [0.6, 0.0],
            reach: 0.2,
        };
        basin.onward(vec![stir], BEAT).await;
        let stirred = flows.recv().await.expect("it flows");
        assert!(stirred[(8 * 32 + 16) * 2] > 0.05, "in parts of the sea");
        app.shutdown_all().await.expect("it stops");
    }
}
