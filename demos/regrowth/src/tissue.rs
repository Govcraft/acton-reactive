//! The actors: cells, and the supervisors that look after groups of them.

use crate::growth::{Group, Growth, Rule, GROWN};
use acton_reactive::prelude::*;
use runtime::mpsc::UnboundedSender;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

/// Something that happened, for whoever watches.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Event {
    /// A cell started.
    Born { cell: u32 },
    /// A cell reached this stage.
    Grew { cell: u32, stage: u32 },
    /// Somebody hurt a cell, which stops because of that.
    Hurt { cell: u32 },
    /// A cell stopped, because it was hurt or because its supervisor told it
    /// to.
    Stopped { cell: u32 },
    /// The supervisor of these cells could not keep one of them alive, and is
    /// started again itself.
    GaveUp { first: u32, cells: u32 },
}

impl Event {
    /// How many words [`packed`](Self::packed) makes of it.
    pub const WORDS: usize = 3;

    /// The event as numbers, which is how the page gets it.
    pub const fn packed(self) -> [u32; Self::WORDS] {
        match self {
            Self::Born { cell } => [0, cell, 0],
            Self::Grew { cell, stage } => [1, cell, stage],
            Self::Hurt { cell } => [2, cell, 0],
            Self::Stopped { cell } => [3, cell, 0],
            Self::GaveUp { first, cells } => [4, first, cells],
        }
    }
}

/// How fast a slide lives, and when its supervisors give up.
#[derive(Clone, Debug)]
pub struct Pace {
    /// How long a cell takes for one stage.
    pub stage: Duration,
    /// The same for a cell that others wait for to grow outwards.
    pub outwards: Duration,
    /// How often a supervisor replaces the same cell, and how long it waits
    /// before it does.
    pub patience: Arc<RestartLimiterConfig>,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            stage: Duration::from_millis(300),
            outwards: Duration::from_millis(28),
            patience: Arc::new(RestartLimiterConfig {
                enabled: true,
                max_restarts: 3,
                window_secs: 60,
                initial_backoff_ms: 1000,
                max_backoff_ms: 3000,
                backoff_multiplier: 1.3,
            }),
        }
    }
}

/// Hurts a cell. Goes to the slide, which hands it down.
#[acton_message]
pub struct Poke {
    pub cell: u32,
}

/// Tells a supervisor to start its children.
#[acton_message]
struct Populate;

/// A cell tells its supervisor that it is there.
#[acton_message]
struct Arrived {
    cell: usize,
    handle: ActorHandle,
}

/// A group tells the one it belongs to that it is there.
#[acton_message]
struct Joined {
    handle: ActorHandle,
}

/// Tells a group that what it grows from is finished.
#[acton_message]
struct Begin;

/// A cell tells its supervisor how far it has grown.
#[acton_message]
struct Reached {
    cell: usize,
    stage: u8,
}

/// A cell tells its supervisor that it is gone.
#[acton_message]
struct Lost {
    cell: usize,
}

/// Tells a cell that it has what it needs for its next stage.
#[acton_message]
struct Grow;

/// The time for a stage is over.
#[acton_message]
struct Ripen;

/// What hurts a cell.
#[acton_message]
struct Wound;

/// A supervisor of cells, of other supervisors, or of both.
#[acton_actor]
struct Tissue {
    cells: Vec<SupervisedChild>,
    parts: Vec<SupervisedChild>,
    handles: Vec<Option<ActorHandle>>,
    growth: Growth,
}

impl Tissue {
    /// Tells these cells to grow, and the parts to begin if nothing is
    /// missing before them.
    fn urge(&self, cells: &[usize]) -> Work {
        let handles = cells.iter().filter_map(|cell| self.handles[*cell].clone());
        let handles: Vec<ActorHandle> = handles.collect();
        let parts: Vec<ActorHandle> = if self.growth.finished() {
            let parts = self.parts.iter();
            parts.filter_map(SupervisedChild::current).collect()
        } else {
            Vec::new()
        };
        Box::pin(async move {
            for cell in handles {
                tell(&cell, Grow).await;
            }
            for part in parts {
                tell(&part, Begin).await;
            }
        })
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

    /// How to make the `nth` cell of a group. Its supervisor does this again
    /// whenever it replaces the cell, so each begins as a new one.
    fn cell(
        self,
        cell: u32,
        nth: usize,
        stage: Duration,
        keeper: ActorHandle,
    ) -> impl Fn(&mut ManagedActor<Idle, Cell>) + Send + Sync + 'static {
        move |actor| {
            let (making, to) = (self.clone(), keeper.clone());
            actor.after_start(move |actor| {
                making.report(Event::Born { cell });
                let (to, handle) = (to.clone(), actor.handle().clone());
                async move { tell(&to, Arrived { cell: nth, handle }).await }
            });

            actor.mutate_on::<Grow>(move |actor, _| {
                // The timer keeps running when its handle is dropped.
                drop(actor.handle().send_after(Ripen, stage));
                Reply::ready()
            });
            let (making, to) = (self.clone(), keeper.clone());
            actor.mutate_on::<Ripen>(move |actor, _| {
                let model = &mut actor.model;
                model.stage = (model.stage + 1).min(GROWN);
                let (to, stage) = (to.clone(), model.stage);
                making.report(Event::Grew {
                    cell,
                    stage: stage.into(),
                });
                Reply::pending(async move { tell(&to, Reached { cell: nth, stage }).await })
            });

            let making = self.clone();
            actor.mutate_on::<Wound>(move |actor, _| {
                making.report(Event::Hurt { cell });
                // A panic would end the whole page, because WebAssembly
                // cannot unwind. So a cell that is hurt stops itself.
                let me = actor.handle().clone();
                Reply::pending(async move { tell(&me, SystemSignal::Terminate).await })
            });
            let (making, to) = (self.clone(), keeper.clone());
            actor.after_stop(move |_| {
                making.report(Event::Stopped { cell });
                let to = to.clone();
                async move { tell(&to, Lost { cell: nth }).await }
            });
        }
    }

    /// How to make the supervisor of a group. The one above it does this
    /// again when it replaces the group.
    fn group(
        self,
        group: Arc<Group>,
        keeper: Option<ActorHandle>,
    ) -> impl Fn(&mut ManagedActor<Idle, Tissue>) + Send + Sync + 'static {
        move |actor| {
            let cells = group.cells.len();
            actor.model.growth = Growth::new(group.rule, cells);
            actor.model.handles = vec![None; cells];
            let keeper = keeper.clone();
            actor.after_start(move |actor| {
                let (me, keeper) = (actor.handle().clone(), keeper.clone());
                async move {
                    tell(&me, Populate).await;
                    // The slide belongs to nobody and begins right away.
                    match keeper {
                        Some(keeper) => tell(&keeper, Joined { handle: me }).await,
                        None => tell(&me, Begin).await,
                    }
                }
            });
            let (making, of) = (self.clone(), Arc::clone(&group));
            actor.mutate_on::<Populate>(move |actor, _| {
                making.populate(actor, &of);
                Reply::ready()
            });
            Self::tend(actor);
            self.clone().care(actor, Arc::clone(&group));
        }
    }

    /// Has a supervisor start its cells and then its parts.
    fn populate(&self, actor: &mut ManagedActor<Started, Tissue>, group: &Group) {
        let me = actor.handle().clone();
        let stage = match group.rule {
            Rule::Outwards(_) => self.pace.outwards,
            Rule::Alone | Rule::InStep => self.pace.stage,
        };
        for (nth, cell) in group.cells.clone().enumerate() {
            let blueprint = self.clone().cell(cell, nth, stage, me.clone());
            let child = ActorConfig::for_supervised_child(format!("cell-{nth}"), me.clone(), None)
                .ok()
                .map(|config| config.with_restart_limiter(Arc::clone(&self.pace.patience)))
                .and_then(|config| actor.supervise_deferred(config, blueprint).ok());
            actor.model.cells.extend(child);
        }
        let tireless = Arc::new(RestartLimiterConfig {
            max_restarts: u32::MAX,
            ..(*self.pace.patience).clone()
        });
        for part in &group.parts {
            let config = ActorConfig::for_supervised_child(part.name.clone(), me.clone(), None);
            let child = config
                .ok()
                .map(|config| {
                    config
                        .with_supervision_strategy(part.strategy)
                        .with_restart_policy(RestartPolicy::Permanent)
                        // Nobody gives up on a whole group.
                        .with_restart_limiter(Arc::clone(&tireless))
                })
                .and_then(|config| {
                    let part = Arc::new(part.clone());
                    let blueprint = self.clone().group(part, Some(me.clone()));
                    actor.supervise_deferred(config, blueprint).ok()
                });
            actor.model.parts.extend(child);
        }
    }

    /// Has a supervisor follow its cells and tell those to grow that can.
    fn tend(tissue: &mut ManagedActor<Idle, Tissue>) {
        tissue.mutate_on::<Begin>(|actor, _| {
            let next = actor.model.growth.begin();
            Reply::pending(actor.model.urge(&next))
        });
        tissue.mutate_on::<Joined>(|actor, ctx| {
            let part = ctx.message().handle.clone();
            let begins = actor.model.growth.finished();
            Reply::pending(async move {
                if begins {
                    tell(&part, Begin).await;
                }
            })
        });
        tissue.mutate_on::<Arrived>(|actor, ctx| {
            let Arrived { cell, handle } = ctx.message().clone();
            let model = &mut actor.model;
            model.handles[cell] = Some(handle);
            let next = model.growth.reached(cell, 0);
            Reply::pending(model.urge(&next))
        });
        tissue.mutate_on::<Reached>(|actor, ctx| {
            let Reached { cell, stage } = *ctx.message();
            let model = &mut actor.model;
            let next = model.growth.reached(cell, stage);
            Reply::pending(model.urge(&next))
        });
        tissue.mutate_on::<Lost>(|actor, ctx| {
            let cell = ctx.message().cell;
            actor.model.handles[cell] = None;
            actor.model.growth.lost(cell);
            Reply::ready()
        });
    }

    /// Has a supervisor hand down what hurts a cell, and replace a part that
    /// has given up.
    fn care(self, tissue: &mut ManagedActor<Idle, Tissue>, group: Arc<Group>) {
        let of = Arc::clone(&group);
        tissue.mutate_on::<Poke>(move |actor, ctx| {
            let cell = ctx.message().cell;
            let own = of.cells.clone().position(|it| it == cell);
            // Nobody is there while it is being replaced.
            let own = own.and_then(|nth| actor.model.handles[nth].clone());
            let part = of.parts.iter().position(|it| it.span().contains(&cell));
            let part = part.and_then(|nth| actor.model.parts.get(nth)?.current());
            Reply::pending(async move {
                if let Some(own) = own {
                    tell(&own, Wound).await;
                } else if let Some(part) = part {
                    tell(&part, Poke { cell }).await;
                }
            })
        });
        // A part that has given up on a cell cannot live without it. It is
        // stopped with all it has left, and the supervision here then starts
        // it again.
        tissue.mutate_on::<SupervisionEscalated>(move |actor, ctx| {
            let tired = &ctx.message().supervisor;
            let mut parts = actor.model.parts.iter().zip(&group.parts);
            let found = parts.find_map(|(child, part)| {
                let handle = child.current().filter(|it| it.id() == *tired)?;
                Some((handle, part.span()))
            });
            if let Some((_, span)) = &found {
                self.report(Event::GaveUp {
                    first: span.start,
                    cells: span.end - span.start,
                });
            }
            Reply::pending(async move {
                if let Some((part, _)) = found {
                    tell(&part, SystemSignal::Terminate).await;
                }
            })
        });
    }
}

/// Starts a slide with all its groups. Send it a [`Poke`] to hurt a cell.
pub async fn prepare(
    app: &mut ActorRuntime,
    slide: Group,
    pace: Pace,
    watch: UnboundedSender<Event>,
) -> ActorHandle {
    let making = Making { pace, watch };
    let mut actor = app.new_actor::<Tissue>();
    making.group(Arc::new(slide), None)(&mut actor);
    actor.start().await
}
