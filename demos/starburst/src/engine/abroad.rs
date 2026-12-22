//! What goes between hosts when several of them share a sky.
//!
//! Each host has a sky of its own that looks after a patch, and in it one
//! ferry for every other patch. A star that leaves for another patch, or an
//! explosion that is felt there, is a message to that ferry, as it would be
//! to a region close by. What the ferry gets it writes down as a [`Letter`],
//! which whoever runs the hosts carries across.
//!
//! No two hosts share a clock, so a letter says how long ago something was.

use super::fabric::Site;
use super::messages::{Absorb, Blast, Enrol};
use super::watch::Watch;
use super::Trouble;
use crate::flight::Feeler;
use crate::marks::Mark;
use crate::matter::Matter;
use crate::space::{Body, Bulk, Gathering, Point, Well};
use crate::stellar::Kind;
use acton_reactive::prelude::*;
use acton_reactive::runtime::mpsc::UnboundedSender;
use std::sync::Arc;

/// Whose mark it is that stands for a whole part of another patch.
pub const CROWD: u32 = 1 << 29;

/// What a patch looks like from another one: its clusters, the stars that
/// are close to there, and the others as the crowds they are.
#[acton_message]
#[derive(Default, PartialEq)]
pub struct News {
    pub from: u32,
    pub marks: Vec<Mark>,
    pub sites: Vec<Site>,
    // Every singularity there is, wherever it is and whoever looks after it.
    pub dark: Vec<Mark>,
}

/// Something one host has for another.
#[derive(Clone, Debug, PartialEq)]
pub enum Letter {
    /// What the patch it comes from looks like now.
    News(News),
    /// A star that moves over.
    Star(Enrol),
    /// A star that has become part of one there.
    Fall(Absorb),
    /// An explosion that is felt there.
    Blast(Blast),
}

/// How many numbers a mark takes, a cluster, a star and an explosion.
const MARK: usize = 14;
const SITE: usize = 9;
const STAR: usize = 14;
const BLAST: usize = 4;

impl Letter {
    /// The letter as plain numbers, for the page to carry.
    pub fn written(&self) -> Vec<f64> {
        match self {
            Self::News(News {
                from,
                marks,
                sites,
                dark,
            }) => {
                let room = 4 + MARK * (marks.len() + dark.len()) + SITE * sites.len();
                let mut words = Vec::with_capacity(room);
                let many = |list: &[Mark]| u32::try_from(list.len()).map_or(f64::MAX, f64::from);
                words.extend([0.0, f64::from(*from), many(marks), many(dark)]);
                for mark in marks.iter().chain(dark) {
                    words.extend(marked(mark));
                }
                for site in sites {
                    let Gathering {
                        body,
                        speed,
                        radius,
                        turning,
                    } = site.hub;
                    words.extend([
                        f64::from(site.cluster),
                        f64::from(u8::from(site.closing)),
                        body.at.0,
                        body.at.1,
                        body.mass,
                        speed.0,
                        speed.1,
                        radius,
                        turning,
                    ]);
                }
                words
            }
            Self::Star(Enrol {
                star,
                life,
                kind,
                bulk,
            }) => starred(1.0, (*star, *life), *kind, bulk),
            Self::Fall(Absorb { into, bulk, kind }) => starred(3.0, (*into, 0), *kind, bulk),
            Self::Blast(Blast { at, heat, might }) => vec![2.0, at.0, at.1, *heat, *might],
        }
    }

    /// Reads what another host has written. It is nothing if that makes no
    /// sense.
    pub fn read(words: &[f64]) -> Option<Self> {
        let (what, words) = words.split_first()?;
        match number(*what)? {
            0 => {
                let ([from, all, dark], words) = words.split_first_chunk()?;
                let room = |all: f64| usize::try_from(number(all)?).ok()?.checked_mul(MARK);
                let (marks, words) = words.split_at_checked(room(*all)?)?;
                let (dark, sites) = words.split_at_checked(room(*dark)?)?;
                let ((marks, _), (dark, _)) = (marks.as_chunks(), dark.as_chunks());
                let (sites, torn) = sites.as_chunks();
                if !torn.is_empty() {
                    return None;
                }
                Some(Self::News(News {
                    from: number(*from)?,
                    marks: marks.iter().map(mark).collect::<Option<_>>()?,
                    sites: sites.iter().map(site).collect::<Option<_>>()?,
                    dark: dark.iter().map(mark).collect::<Option<_>>()?,
                }))
            }
            1 => Some(Self::Star(star(words)?)),
            3 => {
                let Enrol {
                    star, bulk, kind, ..
                } = star(words)?;
                Some(Self::Fall(Absorb {
                    into: star,
                    bulk,
                    kind,
                }))
            }
            2 => {
                let words: &[f64; BLAST] = words.try_into().ok()?;
                let [x, y, heat, might] = *words;
                Some(Self::Blast(Blast {
                    at: (x, y),
                    heat,
                    might,
                }))
            }
            _ => None,
        }
    }
}

/// A whole number that was written as a fraction.
fn number(word: f64) -> Option<u32> {
    let whole = crate::stellar::steps(word, 32);
    ((f64::from(whole) - word).abs() < 0.25).then_some(whole)
}

/// A letter about a star, or about what one was.
fn starred(what: f64, (star, life): (u32, u32), kind: Kind, bulk: &Bulk) -> Vec<f64> {
    vec![
        what,
        f64::from(star),
        f64::from(life),
        f64::from(kind.code()),
        bulk.matter.hydrogen,
        bulk.matter.helium,
        bulk.matter.metals,
        bulk.heat,
        bulk.at.0,
        bulk.at.1,
        bulk.speed.0,
        bulk.speed.1,
        bulk.ghost,
        bulk.swell,
        bulk.ash,
    ]
}

fn star(words: &[f64]) -> Option<Enrol> {
    let words: &[f64; STAR] = words.try_into().ok()?;
    let [star, life, kind, hydrogen, helium, metals, heat, x, y, vx, vy, ghost, swell, ash] =
        *words;
    Some(Enrol {
        star: number(star)?,
        life: number(life)?,
        kind: Kind::of(number(kind)?)?,
        bulk: Bulk {
            matter: Matter {
                hydrogen,
                helium,
                metals,
            },
            heat,
            at: (x, y),
            speed: (vx, vy),
            ghost,
            swell,
            ash,
        },
    })
}

fn marked(mark: &Mark) -> [f64; MARK] {
    let Feeler {
        at,
        speed,
        to,
        then,
        lasts,
    } = mark.path;
    [
        f64::from(mark.who),
        f64::from(mark.kind.code()),
        mark.well.body.mass,
        mark.well.soft,
        mark.gone,
        at.0,
        at.1,
        speed.0,
        speed.1,
        to.0,
        to.1,
        then.0,
        then.1,
        lasts,
    ]
}

fn mark(words: &[f64; MARK]) -> Option<Mark> {
    let [who, kind, mass, soft, gone, x, y, vx, vy, to_x, to_y, then_x, then_y, lasts] = *words;
    let path = Feeler {
        at: (x, y),
        speed: (vx, vy),
        to: (to_x, to_y),
        then: (then_x, then_y),
        lasts,
    };
    let (at, speed) = path.by(gone);
    Some(Mark {
        who: number(who)?,
        kind: Kind::of(number(kind)?)?,
        well: Well {
            body: Body { at, mass },
            soft,
            speed,
        },
        glow: 0.0,
        path,
        gone,
    })
}

fn site(words: &[f64; SITE]) -> Option<Site> {
    let [cluster, closing, x, y, mass, vx, vy, radius, turning] = *words;
    Some(Site {
        cluster: number(cluster)?,
        closing: closing > 0.5,
        hub: Gathering {
            body: Body { at: (x, y), mass },
            speed: (vx, vy),
            radius,
            turning,
        },
    })
}

/// Stands for the sky of another host. Whatever is for that goes to it.
#[acton_actor]
pub struct Ferry {
    to: u32,
    letters: Option<UnboundedSender<(u32, Letter)>>,
}

impl Ferry {
    fn post(&self, letter: Letter) {
        // Nobody waits for it once the sky is given up.
        if let Some(letters) = &self.letters {
            letters.send((self.to, letter)).ok();
        }
    }
}

/// Starts the ferry to a patch.
pub async fn ferry(
    app: &mut ActorRuntime,
    to: u32,
    letters: UnboundedSender<(u32, Letter)>,
    watch: &Watch,
) -> Result<Arc<ActorHandle>, Trouble> {
    let config = ActorConfig::new_with_name(format!("ferry-{to}"))?;
    let mut ferry = app.new_actor_with_config::<Ferry>(config);
    ferry.model = Ferry {
        to,
        letters: Some(letters),
    };
    let count = watch.clone();
    ferry.mutate_on::<News>(move |actor, ctx| {
        count.count();
        actor.model.post(Letter::News(ctx.message().clone()));
        Reply::ready()
    });
    let count = watch.clone();
    ferry.mutate_on::<Enrol>(move |actor, ctx| {
        count.count();
        actor.model.post(Letter::Star(*ctx.message()));
        Reply::ready()
    });
    let count = watch.clone();
    ferry.mutate_on::<Absorb>(move |actor, ctx| {
        count.count();
        actor.model.post(Letter::Fall(*ctx.message()));
        Reply::ready()
    });
    let count = watch.clone();
    ferry.mutate_on::<Blast>(move |actor, ctx| {
        count.count();
        actor.model.post(Letter::Blast(*ctx.message()));
        Reply::ready()
    });
    Ok(Arc::new(ferry.start().await))
}

/// The mark of a crowd that is seen from afar.
pub fn crowd(well: Well, for_how_long: f64) -> Mark {
    let at: Point = well.body.at;
    Mark {
        who: CROWD,
        kind: Kind::Star,
        well,
        glow: 0.0,
        path: Feeler::straight(at, well.speed, for_how_long),
        gone: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        crowd, Absorb, Blast, Body, Bulk, Enrol, Feeler, Gathering, Kind, Letter, Mark, Matter,
    };
    use super::{News, Site, Well};

    #[test]
    fn a_letter_says_the_same_on_the_other_side() {
        let path = Feeler {
            at: (0.5, 0.25),
            speed: (0.01, -0.02),
            to: (0.51, 0.23),
            then: (0.0, 0.01),
            lasts: 1.5,
        };
        let (at, speed) = path.by(0.7);
        let hole = Mark {
            who: 99_999,
            kind: Kind::Hole,
            well: Well::of(Body { at, mass: 312.5 }, speed),
            glow: 0.0,
            path,
            gone: 0.7,
        };
        let site = Site {
            cluster: 3 << 16 | 5,
            closing: true,
            hub: Gathering {
                body: Body {
                    at: (1.0, 2.0),
                    mass: 80.0,
                },
                speed: (0.1, 0.2),
                radius: 0.03,
                turning: -0.5,
            },
        };
        let news = News {
            from: 3,
            marks: vec![hole, crowd(hole.well, 1.0)],
            sites: vec![site],
            dark: vec![hole],
        };
        let star = Enrol {
            star: 77,
            life: 2,
            kind: Kind::Giant,
            bulk: Bulk {
                matter: Matter::pristine(2.0),
                heat: 0.5,
                at: (0.1, 0.2),
                speed: (0.3, 0.4),
                ghost: 1.0,
                swell: 0.25,
                ash: 0.75,
            },
        };
        let fall = Absorb {
            into: 12,
            bulk: star.bulk,
            kind: Kind::Hole,
        };
        let blast = Blast {
            at: (0.6, 0.7),
            heat: 1.5,
            might: 2.5,
        };
        for letter in [
            Letter::News(news),
            Letter::Star(star),
            Letter::Fall(fall),
            Letter::Blast(blast),
        ] {
            assert_eq!(Letter::read(&letter.written()), Some(letter));
        }
    }

    #[test]
    fn a_letter_that_was_torn_is_not_read() {
        let star = Letter::Star(Enrol {
            star: 1,
            life: 0,
            kind: Kind::Star,
            bulk: Bulk::default(),
        });
        let mut words = star.written();
        words.pop();
        assert_eq!(Letter::read(&words), None);
        assert_eq!(Letter::read(&[]), None);
        assert_eq!(Letter::read(&[0.0, 1.0, 5.0, 2.0]), None);
        assert_eq!(Letter::read(&[9.0]), None);
    }
}
