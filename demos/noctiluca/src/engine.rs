//! The actors: the water, the grid, and the specks.
//!
//! The water solves its equations and says how it flows. A speck knows its
//! speed and how that changes, so it goes on by itself. It leaves its course
//! on a board. The grid looks there and sends a message to each speck that
//! the water now takes another way. The page draws what is on the board. In a web page the water has a worker of its own, and each
//! other worker has a grid with its share of the specks. A speck is the
//! same wherever it runs, so none ever has to move to another worker.

use crate::dice::Dice;
use crate::flow::Flow;
use crate::speck::{Course, Current, Span};
use crate::water::{Stir, Water};
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::UnboundedSender;
use acton_reactive::runtime::task::yield_now;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use core::time::Duration;
use std::sync::Arc;

/// The longest step the water takes at once. At twice this it would lose a
/// third of its liveliness.
const STEP: Duration = Duration::from_millis(125);

/// How many specks hear something before they get to act on it. All specks
/// together are far too large for the memory that a processor keeps close by,
/// so a grid that told everybody first would have each of them fetched twice.
const AT_ONCE: usize = 64;

/// Tells a grid how the water flows from now on.
#[derive(Clone, Debug)]
struct Flowing(Arc<Flow>);

/// Tells a speck of a current that takes it off its course.
#[derive(Clone, Copy, Debug)]
struct Swept {
    current: Current,
    /// How long the speck has kept to that course.
    span: Span,
    /// The beat that begins now.
    beat: u16,
}

/// Asks the water to go on for a while, after these pushes.
#[derive(Clone, Debug)]
struct Onward {
    stirs: Vec<Stir>,
    time: Duration,
}

/// Where the specks leave the courses they take, four words for each. The
/// grid looks there to see whom it has to tell what, and the page to see
/// what to draw.
#[derive(Debug)]
pub struct Board {
    words: Vec<[AtomicU32; 4]>,
    /// Whether the grid has told everybody it has to.
    told: AtomicBool,
    /// How many of those have yet to turn.
    owed: AtomicU32,
    handled: AtomicU32,
}

impl Board {
    fn new(specks: u32) -> Self {
        Self {
            words: (0..specks).map(|_| Default::default()).collect(),
            told: AtomicBool::new(false),
            owed: AtomicU32::new(0),
            handled: AtomicU32::new(0),
        }
    }

    /// Writes down the course of a speck.
    fn chart(&self, number: usize, course: &Course) {
        if let Some(words) = self.words.get(number) {
            for (place, word) in words.iter().zip(course.packed()) {
                place.store(word, Ordering::Relaxed);
            }
        }
    }

    /// The courses of all specks.
    fn courses(&self) -> impl Iterator<Item = Course> + '_ {
        let word = |word: &AtomicU32| word.load(Ordering::Relaxed);
        self.words
            .iter()
            .map(move |words| Course::unpacked(words.each_ref().map(word)))
    }

    /// Notes that so many specks have heard something new.
    fn owe(&self, specks: usize) {
        let specks = u32::try_from(specks).unwrap_or(u32::MAX);
        self.owed.store(specks, Ordering::Relaxed);
        self.handled.fetch_add(1, Ordering::Relaxed);
        self.told.store(true, Ordering::Release);
    }

    /// Notes that one of them has turned.
    fn settle(&self) {
        self.handled.fetch_add(1, Ordering::Relaxed);
        self.owed.fetch_sub(1, Ordering::Release);
    }

    /// The courses of all specks for the beat that the grid heard of last,
    /// once every speck that had to turn has done so.
    pub fn read(&self) -> Option<Vec<u32>> {
        if !self.told.load(Ordering::Acquire) || self.owed.load(Ordering::Acquire) > 0 {
            return None;
        }
        self.told.store(false, Ordering::Relaxed);
        let word = |word: &AtomicU32| word.load(Ordering::Relaxed);
        Some(self.words.iter().flatten().map(word).collect())
    }

    /// Messages handled so far, wrapping at 2^32.
    pub fn handled(&self) -> u32 {
        self.handled.load(Ordering::Relaxed)
    }
}

/// A speck of the sea.
#[derive(Debug, Default)]
struct Drifter {
    course: Course,
    number: usize,
    board: Option<Arc<Board>>,
}

/// What every speck does. They share one table of handlers.
fn habits() -> Behavior<Drifter> {
    Behavior::new(|drifter: &mut ManagedActor<Idle, Drifter>| {
        drifter.mutate_on_sync::<Swept>(|drifter, ctx| {
            let model = &mut drifter.model;
            let Swept {
                current,
                span,
                beat,
            } = ctx.message();
            model.course = model.course.turn(current, *span, *beat);
            if let Some(board) = &model.board {
                board.chart(model.number, &model.course);
                board.settle();
            }
        });
    })
}

/// The grid: it knows how the water flows and tells a speck when that takes
/// it off its course.
#[derive(Debug, Default)]
struct Grid {
    specks: Arc<[ActorHandle]>,
    board: Option<Arc<Board>>,
    before: Option<Arc<Flow>>,
    beat: u16,
}

impl Grid {
    /// Takes in how the water flows now, and says which specks have to hear
    /// what of it.
    fn survey(&mut self, now: &Arc<Flow>) -> Vec<(usize, Swept)> {
        let Some(board) = &self.board else {
            return Vec::new();
        };
        let before = self.before.replace(Arc::clone(now));
        let before = before.as_ref().unwrap_or(now);
        let beat = self.beat;
        self.beat = beat.wrapping_add(1);
        let swept = |(number, course): (usize, Course)| {
            let span = now.lasts.times(beat.wrapping_sub(course.since));
            let felt = now.surprise(&course, span)?;
            let current = now.current(before, course.place(span), &felt);
            let swept = Swept {
                current,
                span,
                beat,
            };
            Some((number, swept))
        };
        board.courses().enumerate().filter_map(swept).collect()
    }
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
        let mut handles = Vec::with_capacity(board.words.len());
        for number in 0..board.words.len() {
            let mut drifter = app.new_actor::<Drifter>();
            let course = Course {
                at: [dice.roll(), dice.roll()],
                ..Course::default()
            };
            board.chart(number, &course);
            drifter.model = Drifter {
                course,
                number,
                board: Some(Arc::clone(&board)),
            };
            drifter.follow(&habits);
            handles.push(drifter.start().await);
        }
        let mut grid = app.new_actor::<Grid>();
        grid.model.specks = handles.into();
        grid.model.board = Some(Arc::clone(&board));
        grid.mutate_on::<Flowing>(|grid, ctx| {
            let swept = grid.model.survey(&ctx.message().0);
            if let Some(board) = &grid.model.board {
                board.owe(swept.len());
            }
            let specks = Arc::clone(&grid.model.specks);
            Reply::pending(async move {
                for some in swept.chunks(AT_ONCE) {
                    for (number, swept) in some {
                        if let Some(speck) = specks.get(*number) {
                            speck.send(*swept).await;
                        }
                    }
                    yield_now().await;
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

    /// Where its specks say which courses they take.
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
    use crate::speck::Course;
    use crate::water::{Climate, Stir, Water};
    use acton_reactive::prelude::*;
    use acton_reactive::runtime::mpsc::unbounded_channel;
    use acton_reactive::runtime::task::yield_now;
    use acton_test::prelude::*;
    use core::time::Duration;

    const BEAT: Duration = Duration::from_millis(125);

    async fn courses(reach: &Reach) -> Vec<u32> {
        loop {
            if let Some(courses) = reach.board().read() {
                return courses;
            }
            yield_now().await;
        }
    }

    fn steady(speed: [f32; 2]) -> Flow {
        Flow::new((4, 4), 1.0, vec![speed; 16], BEAT).expect("it fits")
    }

    #[acton_test]
    async fn specks_hear_of_the_water_when_it_changes_and_only_then() {
        let mut app = ActonApp::launch_async().await;
        let reach = Reach::open(&mut app, 500, 4).await;
        // Still water is what they know. Then it flows, and keeps flowing.
        // That takes two messages, for they expect water that gets faster
        // to go on doing so.
        let sea = [[0.0; 2], [0.2, 0.0], [0.2, 0.0], [0.2, 0.0], [0.2, 0.0]];
        let mut heard = Vec::new();
        let mut last = 0;
        for speed in sea {
            reach.carry(steady(speed)).await;
            assert_eq!(courses(&reach).await.len(), 2000, "none is lost");
            let handled = reach.board().handled();
            heard.push(handled - last - 1);
            last = handled;
        }
        assert_eq!(heard, [0, 500, 500, 0, 0]);
        app.shutdown_all().await.expect("it stops");
    }

    #[acton_test]
    async fn the_board_shows_what_a_speck_was_told() {
        let mut app = ActonApp::launch_async().await;
        let reach = Reach::open(&mut app, 3, 4).await;
        let begun: Vec<Course> = reach.board().courses().collect();
        for _ in 0..2 {
            reach.carry(steady([0.0, 0.4])).await;
            courses(&reach).await;
        }
        for (now, then) in reach.board().courses().zip(begun) {
            assert_eq!(now.since, 0, "it needed to hear it once");
            assert!((now.pace[1] - 0.4).abs() < 0.013, "{now:?}");
            assert!((now.at[1] - then.at[1]).abs() < 1e-3, "{now:?}");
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
