//! The actors: a slide that supervises three tissues, and tissues that
//! supervise their cells.

use crate::growth::{Kind, Stages, CELLS, GROWN};
use acton_reactive::prelude::*;
use runtime::mpsc::UnboundedSender;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Something that happened, for whoever watches. A cell is named by its
/// tissue and its place, both counted from 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// A tissue started, for the first time if `life` is 0. It has no cells
    /// yet.
    Raised { tissue: u32, life: u32 },
    /// A tissue stopped after all its cells.
    Fallen { tissue: u32 },
    /// A cell started. `restarts` is how often its tissue has replaced it of
    /// late because it was hurt.
    Born {
        tissue: u32,
        cell: u32,
        life: u32,
        restarts: u32,
    },
    /// A cell reached this stage.
    Grew { tissue: u32, cell: u32, stage: u32 },
    /// Somebody hurt a cell, which stops because of that.
    Hurt { tissue: u32, cell: u32 },
    /// A cell stopped, because it was hurt or because its tissue told it to.
    Stopped { tissue: u32, cell: u32 },
}

impl Event {
    /// How many words [`packed`](Self::packed) makes of it.
    pub const WORDS: usize = 5;

    /// The event as numbers, which is how the page gets it.
    pub const fn packed(self) -> [u32; Self::WORDS] {
        match self {
            Self::Raised { tissue, life } => [0, tissue, 0, life, 0],
            Self::Fallen { tissue } => [1, tissue, 0, 0, 0],
            Self::Born {
                tissue,
                cell,
                life,
                restarts,
            } => [2, tissue, cell, life, restarts],
            Self::Grew {
                tissue,
                cell,
                stage,
            } => [3, tissue, cell, stage, 0],
            Self::Hurt { tissue, cell } => [4, tissue, cell, 0, 0],
            Self::Stopped { tissue, cell } => [5, tissue, cell, 0, 0],
        }
    }
}

/// How fast a slide lives, and when its tissues give up.
#[derive(Clone, Debug)]
pub struct Pace {
    /// How long a cell takes for one stage.
    pub stage: Duration,
    /// How often a tissue replaces the same cell, and how long it waits
    /// before it does.
    pub patience: Arc<RestartLimiterConfig>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            stage: Duration::from_millis(260),
            patience: Arc::new(RestartLimiterConfig {
                enabled: true,
                max_restarts: 3,
                window_secs: 60,
                initial_backoff_ms: 900,
                max_backoff_ms: 3000,
                backoff_multiplier: 1.5,
            }),
        }
    }
}

/// Hurts a cell of a tissue.
#[acton_message]
pub struct Poke {
    pub tissue: u32,
    pub cell: u32,
}

/// Tells a supervisor to start its children.
#[acton_message]
struct Populate;

/// A cell tells its tissue that it is there.
#[acton_message]
struct Arrived {
    cell: usize,
    life: u32,
    handle: ActorHandle,
}

/// A cell tells its tissue how far it has grown.
#[acton_message]
struct Reached {
    cell: usize,
    stage: u8,
}

/// A cell tells its tissue that it is gone.
#[acton_message]
struct Lost {
    cell: usize,
}

/// A tissue tells a cell that it has what it needs for its next stage.
#[acton_message]
struct Grow;

/// The time for a stage is over.
#[acton_message]
struct Ripen;

/// What hurts a cell.
#[acton_message]
struct Wound;

/// The one that supervises the tissues.
#[acton_actor]
struct Slide {
    tissues: Vec<SupervisedChild>,
}

/// One of the tissues.
#[acton_actor]
struct Tissue {
    children: Vec<SupervisedChild>,
    // How far its cells have grown, and those that have been told to go on.
    stages: Stages,
    growing: [bool; CELLS],
    handles: Vec<Option<ActorHandle>>,
}

impl Tissue {
    /// Whom to tell to grow now.
    fn next(&mut self, kind: Kind) -> Vec<ActorHandle> {
        let mut next = Vec::new();
        for (cell, handle) in self.handles.iter().enumerate() {
            if self.growing[cell] || !kind.may_grow(&self.stages, cell) {
                continue;
            }
            if let Some(handle) = handle {
                self.growing[cell] = true;
                next.push(handle.clone());
            }
        }
        next
    }

    const fn note(&mut self, cell: usize, stage: Option<u8>) {
        self.stages[cell] = stage;
        self.growing[cell] = false;
    }
}

/// One cell.
#[acton_actor]
struct Cell {
    stage: u8,
}

/// What a handler still has to do.
type Work = Pin<Box<dyn Future<Output = ()> + Send>>;

/// Sends a message to an actor that may have stopped.
async fn tell(to: &ActorHandle, message: impl ActonMessage + 'static) {
    to.create_envelope(None).try_send(message).await.ok();
}

fn index(number: u32) -> usize {
    usize::try_from(number).unwrap_or(usize::MAX)
}

fn number(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// What all the actors of a slide are told when they are made.
#[derive(Clone)]
struct Making {
    pace: Pace,
    watch: UnboundedSender<Event>,
}

impl Making {
    fn report(&self, event: Event) {
        // Nobody may be watching any more.
        self.watch.send(event).ok();
    }

    /// How to make a cell. Its tissue does this again whenever it replaces
    /// the cell, so each begins as a new one.
    fn cell(
        self,
        kind: Kind,
        cell: usize,
        tissue: ActorHandle,
    ) -> impl Fn(&mut ManagedActor<Idle, Cell>) + Send + Sync + 'static {
        let lives = AtomicU32::new(0);
        move |actor| {
            let life = lives.fetch_add(1, Ordering::Relaxed);
            let keeper = tissue.clone();
            actor.after_start(move |actor| {
                let (keeper, handle) = (keeper.clone(), actor.handle().clone());
                async move { tell(&keeper, Arrived { cell, life, handle }).await }
            });

            let stage = self.pace.stage;
            actor.mutate_on::<Grow>(move |actor, _| {
                // The timer keeps running when its handle is dropped.
                drop(actor.handle().send_after(Ripen, stage));
                Reply::ready()
            });
            let keeper = tissue.clone();
            actor.mutate_on::<Ripen>(move |actor, _| {
                let model = &mut actor.model;
                model.stage = (model.stage + 1).min(GROWN);
                let (keeper, stage) = (keeper.clone(), model.stage);
                Reply::pending(async move { tell(&keeper, Reached { cell, stage }).await })
            });

            let making = self.clone();
            actor.mutate_on::<Wound>(move |actor, _| {
                making.report(Event::Hurt {
                    tissue: kind.number(),
                    cell: number(cell),
                });
                // A panic would end the whole page, because WebAssembly
                // cannot unwind. So a cell that is hurt stops itself.
                let me = actor.handle().clone();
                Reply::pending(async move { tell(&me, SystemSignal::Terminate).await })
            });
            let (making, keeper) = (self.clone(), tissue.clone());
            actor.after_stop(move |_| {
                making.report(Event::Stopped {
                    tissue: kind.number(),
                    cell: number(cell),
                });
                let keeper = keeper.clone();
                async move { tell(&keeper, Lost { cell }).await }
            });
        }
    }

    /// How to make a tissue. The slide does this again when the tissue has
    /// given up on one of its cells.
    fn tissue(
        self,
        kind: Kind,
    ) -> impl Fn(&mut ManagedActor<Idle, Tissue>) + Send + Sync + 'static {
        let lives = AtomicU32::new(0);
        move |actor| {
            let life = lives.fetch_add(1, Ordering::Relaxed);
            let tissue = kind.number();
            actor.model.handles = vec![None; CELLS];
            let making = self.clone();
            actor.after_start(move |actor| {
                making.report(Event::Raised { tissue, life });
                let me = actor.handle().clone();
                async move { tell(&me, Populate).await }
            });
            let making = self.clone();
            actor.after_stop(move |_| {
                making.report(Event::Fallen { tissue });
                async {}
            });

            let making = self.clone();
            actor.mutate_on::<Populate>(move |actor, _| {
                let me = actor.handle().clone();
                for cell in 0..CELLS {
                    let blueprint = making.clone().cell(kind, cell, me.clone());
                    let child =
                        ActorConfig::for_supervised_child(format!("cell-{cell}"), me.clone(), None)
                            .ok()
                            .map(|config| {
                                config.with_restart_limiter(Arc::clone(&making.pace.patience))
                            })
                            .and_then(|config| actor.supervise_deferred(config, blueprint).ok());
                    actor.model.children.extend(child);
                }
                Reply::ready()
            });
            actor.mutate_on::<Poke>(|actor, ctx| {
                let child = actor.model.children.get(index(ctx.message().cell));
                // Nobody is there while it is being replaced.
                let cell = child.and_then(SupervisedChild::current);
                Reply::pending(async move {
                    if let Some(cell) = cell {
                        tell(&cell, Wound).await;
                    }
                })
            });
            self.clone().tend(actor, kind);
        }
    }

    /// Has a tissue follow its cells and tell those to grow that can.
    fn tend(self, tissue: &mut ManagedActor<Idle, Tissue>, kind: Kind) {
        let making = self.clone();
        tissue.mutate_on::<Arrived>(move |actor, ctx| {
            let Arrived { cell, life, handle } = ctx.message().clone();
            let model = &mut actor.model;
            let status = model.children.get(cell).map(SupervisedChild::status);
            making.report(Event::Born {
                tissue: kind.number(),
                cell: number(cell),
                life,
                restarts: status.map_or(0, |status| number(status.restarts_in_window())),
            });
            model.handles[cell] = Some(handle);
            model.note(cell, Some(0));
            urge(model.next(kind))
        });
        let making = self;
        tissue.mutate_on::<Reached>(move |actor, ctx| {
            let Reached { cell, stage } = *ctx.message();
            making.report(Event::Grew {
                tissue: kind.number(),
                cell: number(cell),
                stage: stage.into(),
            });
            actor.model.note(cell, Some(stage));
            urge(actor.model.next(kind))
        });
        tissue.mutate_on::<Lost>(|actor, ctx| {
            let cell = ctx.message().cell;
            actor.model.handles[cell] = None;
            actor.model.note(cell, None);
            Reply::ready()
        });
    }
}

/// Tells these cells to grow.
fn urge(cells: Vec<ActorHandle>) -> Work {
    Reply::pending(async move {
        for cell in cells {
            tell(&cell, Grow).await;
        }
    })
}

/// Starts a slide with a tissue of each kind. Send it a [`Poke`] to hurt a
/// cell.
pub async fn prepare(
    app: &mut ActorRuntime,
    pace: Pace,
    watch: UnboundedSender<Event>,
) -> ActorHandle {
    let making = Making { pace, watch };
    let mut slide = app.new_actor::<Slide>();
    slide.after_start(|actor| {
        let me = actor.handle().clone();
        async move { tell(&me, Populate).await }
    });
    slide.mutate_on::<Populate>(move |actor, _| {
        let me = actor.handle().clone();
        for kind in Kind::ALL {
            let child = ActorConfig::for_supervised_child(kind.name(), me.clone(), None)
                .ok()
                .map(|config| {
                    config
                        .with_supervision_strategy(kind.strategy())
                        .with_restart_policy(RestartPolicy::Permanent)
                        // The slide never gives up on a tissue.
                        .with_restart_limiter(RestartLimiterConfig {
                            max_restarts: u32::MAX,
                            ..(*making.pace.patience).clone()
                        })
                })
                .and_then(|config| {
                    let blueprint = making.clone().tissue(kind);
                    actor.supervise_deferred(config, blueprint).ok()
                });
            actor.model.tissues.extend(child);
        }
        Reply::ready()
    });
    // A tissue that has given up on a cell cannot live without it. It is
    // stopped with all it has left, and the slide's own supervision then
    // starts it again.
    slide.mutate_on::<SupervisionEscalated>(|actor, ctx| {
        let given_up = &ctx.message().supervisor;
        let mut tissues = actor.model.tissues.iter();
        let tissue = tissues.find_map(|child| child.current().filter(|it| it.id() == *given_up));
        Reply::pending(async move {
            if let Some(tissue) = tissue {
                tell(&tissue, SystemSignal::Terminate).await;
            }
        })
    });
    slide.mutate_on::<Poke>(|actor, ctx| {
        let poke = ctx.message().clone();
        let tissue = actor.model.tissues.get(index(poke.tissue));
        let tissue = tissue.and_then(SupervisedChild::current);
        Reply::pending(async move {
            if let Some(tissue) = tissue {
                tell(&tissue, poke).await;
            }
        })
    });
    slide.start().await
}
