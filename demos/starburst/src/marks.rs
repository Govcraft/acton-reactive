//! The marks that stars leave in the sky, and what others make of them.
//!
//! No star knows its neighbours. Each leaves a mark where it is: how heavy
//! it is, and the feeler that says where it goes. A region sorts the marks
//! into the parts of its sky, and a part adds up what is in it, so that from
//! afar it pulls as one. A star feels all of that where it is. And where two
//! feelers cross, the region knows which two stars will meet, and when.

use crate::flight::{Course, Feeler, Pulls};
use crate::patch;
use crate::space::{
    approach, captures, dot, horizon, length, plunge, plus, scaled, span, spiral, spirals, tears,
    width, Body, Point, Well, GRAVITY, HIT, SOFT, TOUCH,
};
use crate::stellar::{steps, Kind};
use core::f64::consts::PI;

/// What a star leaves in the sky for others to feel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mark {
    /// Whose it is, and what that is.
    pub who: u32,
    pub kind: Kind,
    /// Where that was when the marks were sorted, how heavy and how fast.
    pub well: Well,
    /// How much it adds to the resting heat of a star right next to it.
    pub glow: f64,
    /// The way it takes, and how many seconds of that were over.
    pub path: Feeler,
    pub gone: f64,
}

impl Mark {
    /// The same mark some `seconds` later: whose it is has gone on.
    #[must_use]
    pub fn later(&self, seconds: f64) -> Self {
        let gone = self.gone + seconds;
        let (at, speed) = self.path.by(gone);
        let mut well = self.well;
        (well.body.at, well.speed) = (at, speed);
        Self {
            well,
            gone,
            ..*self
        }
    }
}

/// How many times its own width a part of the sky has to be away before
/// everything in it pulls as one mass.
const OPEN: f64 = 2.0;

/// How wrong the pull of a part may be if it is taken as one mass closer by
/// than that, as a change of speed in a second. A star in a calm sky drifts
/// a small share of the way to its neighbour in all the time it looks
/// ahead, if it is off by this much.
const SLIGHT: f64 = 1.0e-4;

/// A part of the sky with no more marks than this is not divided.
const FEW: usize = 4;

/// How far a star may be from where its region thinks it is.
const DOUBT: f64 = 0.004;

/// The marks of a region, sorted by where they are, so that the pull of a
/// great many adds up quickly.
///
/// The sky is halved again and again until each part holds a few. Seen from
/// far away a whole part pulls as one. That is how Barnes and Hut add up
/// galaxies.
#[derive(Clone, Debug, Default)]
pub struct Masses {
    // Each part is followed by all the parts inside it.
    parts: Vec<Part>,
    marks: Vec<Mark>,
}

/// A part of the sky with marks in it.
#[derive(Clone, Copy, Debug, Default)]
struct Part {
    // All of its mass as one, and its corners.
    whole: Well,
    low: Point,
    high: Point,
    // Where the first part begins that is not inside this one.
    past: usize,
    // From how far away it pulls as one, squared.
    clear: f64,
    // Its marks, if it is not divided any further.
    marks: (usize, usize),
}

impl Part {
    /// Whether this place is in it, or almost.
    fn holds(&self, at: Point) -> bool {
        let inside = |at: f64, low: f64, high: f64| (low - DOUBT..=high + DOUBT).contains(&at);
        inside(at.0, self.low.0, self.high.0) && inside(at.1, self.low.1, self.high.1)
    }

    /// From how far away it pulls as one, squared.
    ///
    /// How wrong that is falls with the fourth power of the distance, and
    /// is the less the lighter the part. So most of a calm sky can be taken
    /// together from close by, and what is around something heavy cannot.
    fn blurs(&self) -> f64 {
        let across = plus(self.high, scaled(self.low, -1.0));
        let room = across.0.max(across.1);
        let square = room * room;
        let slight = (GRAVITY * self.whole.body.mass.max(0.0) * square / SLIGHT).sqrt();
        slight.clamp(square, OPEN * OPEN * square)
    }

    /// Whether it pulls as one on what is this far from its middle.
    fn distant(&self, way: Point) -> bool {
        dot(way, way) > self.clear
    }
}

/// Two parts, or a part and a mark, as one mass with one speed.
fn both(one: Well, other: Well) -> Well {
    let mass = one.body.mass + other.body.mass;
    let share = if mass > 0.0 {
        other.body.mass / mass
    } else {
        0.5
    };
    let between = |a: Point, b: Point| plus(scaled(a, 1.0 - share), scaled(b, share));
    Well {
        body: Body {
            at: between(one.body.at, other.body.at),
            mass,
        },
        soft: 0.0,
        speed: between(one.speed, other.speed),
    }
}

/// Into how many parts so many marks are divided at most.
const fn halves(marks: usize) -> usize {
    let mut ends = 1;
    while marks > FEW * ends {
        ends *= 2;
    }
    2 * ends - 1
}

/// Puts each of the marks where its place is among the `places`, without a
/// copy of them all.
fn arrange(marks: &mut [Mark], places: &mut [(Point, usize)]) {
    for start in 0..places.len() {
        let mut here = start;
        // Each goes where the one before it came from, until the round is
        // complete.
        while let Some((_, nth)) = places.get_mut(here) {
            let from = std::mem::replace(nth, here);
            if from == start || from == here {
                break;
            }
            marks.swap(here, from);
            here = from;
        }
    }
}

impl Masses {
    /// Sorts marks by where they are.
    pub fn new(marks: Vec<Mark>) -> Self {
        let mut sorted = Self::default();
        sorted.renew(marks);
        sorted
    }

    /// Hands back the room the marks were in, to write new ones there.
    pub fn clear(&mut self) -> Vec<Mark> {
        self.parts.clear();
        let mut room = std::mem::take(&mut self.marks);
        room.clear();
        room
    }

    /// Sorts other marks instead, right where they are. There are a great
    /// many of them, so they are not copied anywhere.
    pub fn renew(&mut self, marks: Vec<Mark>) {
        self.parts.clear();
        self.parts.reserve_exact(halves(marks.len()));
        self.marks = marks;
        let mut places: Vec<(Point, usize)> = self
            .marks
            .iter()
            .enumerate()
            .map(|(nth, mark)| (mark.well.body.at, nth))
            .collect();
        if places.is_empty() {
            return;
        }
        self.sort(&mut places, 0);
        arrange(&mut self.marks, &mut places);
    }

    /// Sorts some places into a part, halving the longer side while there
    /// are too many. The first of them is the `first` of all. Gives back
    /// what is there as one.
    fn sort(&mut self, places: &mut [(Point, usize)], first: usize) -> Well {
        let here = self.parts.len();
        let far = (f64::INFINITY, f64::INFINITY);
        let (low, high) = places
            .iter()
            .fold((far, scaled(far, -1.0)), |(low, high), (at, _)| {
                (
                    (low.0.min(at.0), low.1.min(at.1)),
                    (high.0.max(at.0), high.1.max(at.1)),
                )
            });
        self.parts.push(Part {
            low,
            high,
            ..Part::default()
        });
        let last = first + places.len();
        let whole = if places.len() <= FEW {
            let own = places.iter().filter_map(|(_, nth)| self.marks.get(*nth));
            own.map(|mark| mark.well).reduce(both).unwrap_or_default()
        } else {
            let wide = high.0 - low.0 > high.1 - low.1;
            let along = |(at, _): &(Point, usize)| if wide { at.0 } else { at.1 };
            let half = places.len() / 2;
            places.select_nth_unstable_by(half, |a, b| along(a).total_cmp(&along(b)));
            let (left, right) = places.split_at_mut(half);
            both(self.sort(left, first), self.sort(right, first + half))
        };
        let past = self.parts.len();
        if let Some(part) = self.parts.get_mut(here) {
            part.whole = whole;
            part.clear = part.blurs();
            part.past = past;
            if past == here + 1 {
                part.marks = (first, last);
            }
        }
        whole
    }

    /// All of them together.
    pub fn whole(&self) -> Well {
        self.parts
            .first()
            .map_or_else(Well::default, |all| all.whole)
    }

    /// Each of them.
    pub fn each(&self) -> &[Mark] {
        &self.marks
    }

    /// What of them there is to feel between two corners: each mark that
    /// is close to there, and every part further off as one mass, which is
    /// made a mark by `crowd`.
    pub fn seen(&self, corners: (Point, Point), crowd: impl Fn(Well) -> Mark) -> Vec<Mark> {
        let mut seen = Vec::new();
        let mut next = 0;
        while let Some(part) = self.parts.get(next) {
            let across = plus(part.high, scaled(part.low, -1.0));
            let middle = scaled(plus(part.low, part.high), 0.5);
            let half = across.0.max(across.1) / 2.0;
            let (first, last) = part.marks;
            if patch::off(corners, middle) - half > (2.0 * OPEN).mul_add(half, DOUBT) {
                seen.push(crowd(part.whole));
                next = part.past;
            } else {
                let near = self.marks.get(first..last).unwrap_or_default();
                seen.extend_from_slice(near);
                next += 1;
            }
        }
        seen
    }

    /// Lets a star feel all of them, `ago` seconds after they were sorted.
    ///
    /// The star does not feel the marks that are its `own`, which are
    /// about where it `was` when they were sorted. It hears of every mark
    /// that it comes across one by one through `meet`, given the square of
    /// how far off that is.
    pub fn sense(
        &self,
        pulls: &mut Pulls,
        ago: f64,
        (own, was): (impl Fn(u32) -> bool, Point),
        mut meet: impl FnMut(&Mark, f64),
    ) {
        let at = pulls.place();
        let mut next = 0;
        while let Some(part) = self.parts.get(next) {
            let now = part.whole.later(ago);
            let way = plus(now.body.at, scaled(at, -1.0));
            if part.distant(way) && !part.holds(was) {
                pulls.gather(now);
                next = part.past;
                continue;
            }
            next += 1;
            let (first, last) = part.marks;
            for mark in self.marks.get(first..last).unwrap_or_default() {
                if own(mark.who) {
                    continue;
                }
                let now = mark.well.later(ago);
                let way = plus(now.body.at, scaled(at, -1.0));
                pulls.heed(now, || Course::along(&mark.path, mark.gone + ago));
                meet(mark, dot(way, way));
            }
        }
    }

    /// The middles of the parts in which marks are so close together that
    /// there may be this many within `far` of one place.
    pub fn crowded(&self, far: f64, least: usize) -> impl Iterator<Item = Point> + '_ {
        // How much room each of them has then.
        let room = PI * far * far / count(least.max(1));
        self.parts.iter().filter_map(move |part| {
            let (first, end) = part.marks;
            let sides = plus(part.high, scaled(part.low, -1.0));
            let close = end > first && sides.0 * sides.1 <= room * count(end - first);
            close.then(|| scaled(plus(part.low, part.high), 0.5))
        })
    }

    /// Shows every mark that is no further than this from a place, by where
    /// they were when they were sorted, with the square of how far that is.
    pub fn near(&self, at: Point, far: f64, mut see: impl FnMut(&Mark, f64)) {
        let off = |at: f64, low: f64, high: f64| at - at.clamp(low, high);
        let mut next = 0;
        while let Some(part) = self.parts.get(next) {
            let way = (
                off(at.0, part.low.0, part.high.0),
                off(at.1, part.low.1, part.high.1),
            );
            if dot(way, way) > far * far {
                next = part.past;
                continue;
            }
            next += 1;
            let (first, last) = part.marks;
            for mark in self.marks.get(first..last).unwrap_or_default() {
                let way = plus(mark.well.body.at, scaled(at, -1.0));
                if dot(way, way) <= far * far {
                    see(mark, dot(way, way));
                }
            }
        }
    }
}

impl From<Masses> for Vec<Mark> {
    fn from(sorted: Masses) -> Self {
        sorted.marks
    }
}

/// Two stars that become one: the one that goes, the one it is part of from
/// then on, and in how many seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Meeting {
    pub goes: u32,
    pub stays: u32,
    pub when: f64,
}

/// Into how many steps the time until two singularities are the closest is
/// divided, to see when they come close enough.
const STEPS: u8 = 16;

/// How far a star may end up from where its feeler says because of another
/// one that it has not reckoned with.
const SWERVE: f64 = 1.5e-3;

/// How far around itself a star takes notice of another one. Two that pass
/// each other further off than both of them reach do not become one.
pub fn reach(mark: &Mark) -> f64 {
    let mass = mark.well.body.mass;
    if mark.kind == Kind::Hole {
        // It tears a star apart from further off than it touches it.
        let tidal = 2.0 * TOUCH * mass.max(1.0).cbrt();
        tidal.max(spiral(mass)).max(2.0 * horizon(mass))
    } else if mass > 1.0 {
        TOUCH * width(mass)
    } else {
        0.6 * TOUCH
    }
}

/// Whether two stars whose feelers cross become one there.
///
/// A singularity takes in whatever it tears apart, a neutron star any star
/// that it meets, and otherwise the heavier the lighter.
pub fn meets(one: &Mark, other: &Mark, crossing: &Crossing) -> Option<Meeting> {
    let (when, far) = (crossing.when, crossing.far);
    let then = |mark: &Mark| {
        let (at, speed) = Course::along(&mark.path, mark.gone).by(when);
        let mass = mark.well.body.mass;
        (Body { at, mass }, speed)
    };
    let (here, there) = (then(one), then(other));
    let dark = |mark: &Mark| mark.kind == Kind::Hole;
    // Nothing is too fast for a singularity, but another one has nothing
    // that it could tear apart.
    let fatal = |hole: &Mark, star: &Mark| {
        let (weight, mass) = (hole.well.body.mass, star.well.body.mass);
        dark(hole)
            && far
                <= if dark(star) {
                    plunge(weight, mass)
                } else {
                    tears(weight, mass)
                }
    };
    let whirls = || dark(one) && dark(other) && spirals(here, there);
    let one_star = far <= HIT
        || fatal(one, other)
        || fatal(other, one)
        || captures(here, there, TOUCH)
        || whirls();
    let rank = |mark: &Mark| {
        let kind = match mark.kind {
            Kind::Star | Kind::Giant | Kind::Dwarf => 0,
            Kind::Neutron => 1,
            Kind::Hole => 2,
        };
        (kind, mark.well.body.mass, mark.who)
    };
    let (goes, stays) = if rank(one) < rank(other) {
        (one.who, other.who)
    } else {
        (other.who, one.who)
    };
    // Two singularities are one as soon as they are that close, and not only
    // when they are the closest.
    let plunged = |when: &f64| {
        let at = |mark: &Mark| Course::along(&mark.path, mark.gone).by(*when).0;
        let far = plunge(one.well.body.mass, other.well.body.mass);
        span(at(one), at(other)) <= far
    };
    let when = if one_star && dark(one) && dark(other) {
        let mut steps = (0..STEPS).map(|nth| when * f64::from(nth) / f64::from(STEPS));
        steps.find(plunged).unwrap_or(when)
    } else {
        when
    };
    one_star.then_some(Meeting { goes, stays, when })
}

/// Whether a star would end up somewhere else than its feeler says because
/// of another one that passes it by.
pub fn swerves(mark: &Mark, other: &Mark, crossing: &Crossing) -> bool {
    let left = mark.path.lasts - mark.gone - crossing.when;
    let passing = length(plus(mark.well.speed, scaled(other.well.speed, -1.0)));
    let far = length((crossing.far, SOFT));
    let kick = 2.0 * GRAVITY * other.well.body.mass / (far * passing.max(1e-3));
    left > 0.0 && kick * left > SWERVE
}

/// How wide a cell is in which feelers are held against each other. That is
/// about as far as two stars are from each other when they begin.
const CELL: f64 = 0.012;

/// Two stars whose feelers cross.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Crossing {
    /// Which two of the marks.
    pub one: usize,
    pub other: usize,
    /// In how many seconds they are the closest, and how close.
    pub when: f64,
    pub far: f64,
}

/// The way a star takes in the time that a region looks ahead.
struct Swept<'a> {
    mark: &'a Mark,
    // Where it is at the end of that, and how fast.
    to: (Point, Point),
    reach: f64,
    // The first and the last cell it goes through, across and down.
    first: (usize, usize),
    last: (usize, usize),
}

/// Finds every two stars whose feelers come closer than the reach of both
/// within some seconds `ahead`, the first ones first.
///
/// Nobody looks for neighbours. Each feeler is entered into the cells it
/// goes through, and only those that meet in a cell are compared.
pub fn crossings(marks: &[Mark], ahead: f64, reach: impl Fn(&Mark) -> f64) -> Vec<Crossing> {
    const NONE: usize = usize::MAX;
    let mut swept: Vec<Swept<'_>> = marks
        .iter()
        .map(|mark| Swept {
            mark,
            to: Course::along(&mark.path, mark.gone).by(ahead),
            reach: reach(mark),
            first: (0, 0),
            last: (0, 0),
        })
        .collect();
    // The corners of all of it.
    let boxed = |one: &Swept<'_>| {
        let (from, to) = (one.mark.well.body.at, one.to.0);
        // On a curve it may be a little outside of its two ends.
        let room = one.reach + strayed(one.mark.well.speed, one.to.1, ahead);
        (
            (from.0.min(to.0) - room, from.1.min(to.1) - room),
            (from.0.max(to.0) + room, from.1.max(to.1) + room),
        )
    };
    let far = (f64::INFINITY, f64::INFINITY);
    let (low, high) =
        swept
            .iter()
            .map(boxed)
            .fold((far, scaled(far, -1.0)), |(low, high), (one, other)| {
                (
                    (low.0.min(one.0), low.1.min(one.1)),
                    (high.0.max(other.0), high.1.max(other.1)),
                )
            });
    if marks.len() < 2 {
        return Vec::new();
    }
    // A few stars far from all others do not make for a great many cells.
    let (wide, tall) = (high.0 - low.0, high.1 - low.1);
    let most = f64::from(steps(4.0f64.mul_add(count(marks.len()), 1024.0), 24));
    let side = CELL.max((wide * tall / most).sqrt());
    let cell = |at: f64, low: f64| {
        let nth = steps((at - low) / side, 20);
        usize::try_from(nth).unwrap_or_default()
    };
    let columns = cell(high.0, low.0) + 1;
    let rows = cell(high.1, low.1) + 1;
    for one in &mut swept {
        let (from, to) = boxed(one);
        one.first = (cell(from.0, low.0), cell(from.1, low.1));
        one.last = (cell(to.0, low.0), cell(to.1, low.1));
    }
    // The last feeler that was entered into each cell, and for each that
    // was entered the one before it.
    let mut last = vec![NONE; columns * rows];
    let mut entered: Vec<(usize, usize)> = Vec::with_capacity(2 * marks.len());
    let mut found = Vec::new();
    for (nth, one) in swept.iter().enumerate() {
        for row in one.first.1..=one.last.1 {
            for column in one.first.0..=one.last.0 {
                let Some(last) = last.get_mut(row * columns + column) else {
                    continue;
                };
                let mut next = *last;
                *last = entered.len();
                entered.push((nth, next));
                while let Some((before, earlier)) = entered.get(next).copied() {
                    next = earlier;
                    let Some(other) = swept.get(before) else {
                        continue;
                    };
                    // Two that share several cells are compared in the
                    // first one only.
                    let corner = (
                        one.first.0.max(other.first.0),
                        one.first.1.max(other.first.1),
                    );
                    if corner != (column, row) {
                        continue;
                    }
                    if let Some((when, far)) = closest(one, other, ahead) {
                        found.push(Crossing {
                            one: before,
                            other: nth,
                            when,
                            far,
                        });
                    }
                }
            }
        }
    }
    found.sort_unstable_by(|a, b| a.when.total_cmp(&b.when).then(a.far.total_cmp(&b.far)));
    found
}

/// A number of things as a number to reckon with.
fn count(things: usize) -> f64 {
    f64::from(u32::try_from(things).unwrap_or(u32::MAX))
}

/// How far a way that begins and ends with these speeds may be from the
/// straight one, with some to spare.
fn strayed(speed: Point, then: Point, lasts: f64) -> f64 {
    length(plus(then, scaled(speed, -1.0))) * lasts / 4.0
}

/// When and how close two stars pass each other, if that is within the
/// reach of both.
fn closest(one: &Swept<'_>, other: &Swept<'_>, ahead: f64) -> Option<(f64, f64)> {
    const SLICES: u32 = 5;
    let reach = one.reach + other.reach;
    // Most are out of reach however they turn.
    let from = |swept: &Swept<'_>| swept.mark.well.body.at;
    let mean = |swept: &Swept<'_>| scaled(plus(swept.to.0, scaled(from(swept), -1.0)), 1.0 / ahead);
    let straight = approach((from(one), mean(one)), (from(other), mean(other)), ahead);
    let stray = |swept: &Swept<'_>| strayed(swept.mark.well.speed, swept.to.1, ahead);
    if straight.1 > reach + stray(one) + stray(other) {
        return None;
    }
    let slice = ahead / f64::from(SLICES);
    let mut best: Option<(f64, f64)> = None;
    let course = |swept: &Swept<'_>| Course::along(&swept.mark.path, swept.mark.gone);
    let (course, other_course) = (course(one), course(other));
    let (mut here, mut there) = (from(one), from(other));
    for nth in 1..=SLICES {
        let time = f64::from(nth) * slice;
        let (to, other_to) = (course.by(time).0, other_course.by(time).0);
        let pace = |from: Point, to: Point| scaled(plus(to, scaled(from, -1.0)), 1.0 / slice);
        let (when, far) = approach(
            (here, pace(here, to)),
            (there, pace(there, other_to)),
            slice,
        );
        if best.is_none_or(|(_, least)| far < least) {
            best = Some((time - slice + when, far));
        }
        (here, there) = (to, other_to);
    }
    best.filter(|(_, far)| *far <= reach)
}

#[cfg(test)]
mod tests {
    use super::{crossings, halves, meets, reach, swerves, Crossing, Mark, Masses, Meeting};
    use crate::dice::Dice;
    use crate::flight::{Course, Feeler, Pulls};
    use crate::space::{
        dot, horizon, length, plunge, plus, scaled, tears, Body, Extent, Point, Well, GRAIN, HIT,
        HUDDLE, QUORUM, SHORTEST, TOUCH,
    };
    use crate::stellar::Kind;

    const SKY: Extent = Extent {
        wide: 6.0,
        tall: 4.0,
    };

    fn mark(who: u32, at: Point, speed: Point, mass: f64) -> Mark {
        Mark {
            who,
            well: Well::of(Body { at, mass }, speed),
            path: Feeler::straight(at, speed, 1.0),
            ..Mark::default()
        }
    }

    fn many(count: u32) -> Vec<Mark> {
        let mut dice = Dice::new(11);
        (0..count)
            .map(|who| {
                let at = (6.0 * dice.roll(), 4.0 * dice.roll());
                let speed = (0.01 * dice.swing(), 0.01 * dice.swing());
                mark(who, at, speed, 20.0f64.mul_add(dice.roll(), 1.0))
            })
            .collect()
    }

    /// What pulls on the star `who` at its place, once as its region's marks
    /// say and once added up one by one.
    fn felt(marks: &[Mark], who: u32) -> (Point, Point) {
        let sorted = Masses::new(marks.to_vec());
        let own = marks.iter().find(|mark| mark.who == who);
        let at = own.map_or((0.0, 0.0), |own| own.well.body.at);
        let mut pulls = Pulls::on(Body { at, mass: 1.0 }, (0.0, 0.0), 0.0);
        sorted.sense(&mut pulls, 0.0, (|one| one == who, at), |_, _| ());
        let others = marks.iter().filter(|mark| mark.who != who);
        let exact = others.fold((0.0, 0.0), |sum, mark| mark.well.adds(sum, at));
        // A moment is all it takes to see how hard it is pulled.
        let path = pulls.venture((0.0, 0.0), 1e-3, 1e-3, SKY);
        (scaled(path.then, 1.0 / path.lasts), exact)
    }

    #[test]
    fn a_star_does_not_feel_itself() {
        let alone = [mark(5, (0.5, 0.5), (0.0, 0.0), 30.0)];
        assert_eq!(felt(&alone, 5).0, (0.0, 0.0));
        // Two that pull at each other do so equally and against each other.
        let two = [alone[0], mark(6, (0.52, 0.51), (0.0, 0.0), 30.0)];
        let ((one, _), (other, _)) = (felt(&two, 5), felt(&two, 6));
        assert!(length(one) > 1e-3 && length(plus(one, other)) < 1e-6 * length(one));
        // A star far out in a cluster is still not pulled by its own mark,
        // even if its region has it a little beside where it is.
        let mut marks = many(300);
        marks.push(mark(999, (9.0, 9.0), (0.0, 0.0), 5000.0));
        let sorted = Masses::new(marks.clone());
        let mut pulls = Pulls::of((9.001, 9.002), []);
        sorted.sense(&mut pulls, 0.0, (|one| one == 999, (9.0, 9.0)), |_, _| ());
        assert!(pulls.close().all(|well| well.body.mass < 100.0));
    }

    #[test]
    fn far_masses_pull_as_one_and_none_is_left_out_or_counted_twice() {
        let marks = many(800);
        let whole: f64 = marks.iter().map(|mark| mark.well.body.mass).sum();
        let sorted = Masses::new(marks.clone());
        assert!((sorted.whole().body.mass - whole).abs() < 1e-6);
        let mut each: Vec<u32> = sorted.each().iter().map(|mark| mark.who).collect();
        each.sort_unstable();
        assert!(each.into_iter().eq(0..800));
        let (mut pulls, mut worst, mut squares) = (0.0, 0.0f64, 0.0);
        for who in 0..200 {
            let (felt, exact) = felt(&marks, who);
            // Pulls that all but cancel out are small and the errors in
            // them are not, so this is about how far off they are, and not
            // about how large a share of the pull that is.
            let off = length(plus(felt, scaled(exact, -1.0)));
            pulls += length(exact) / 200.0;
            worst = worst.max(off);
            squares += off * off / 200.0;
        }
        // They pull more than thirty times as hard as that is off.
        let usual = squares.sqrt();
        assert!(pulls > 0.003, "{pulls}");
        assert!(usual < 1.0e-4 && worst < 8.0e-4, "{usual} {worst}");
        assert_eq!(Masses::new(Vec::new()).whole(), Well::default());
    }

    #[test]
    fn marks_are_sorted_where_they_are_and_none_changes() {
        let mut sorted = Masses::default();
        for count in [0, 1, 4, 5, 9, 800, 300, 1000] {
            let marks = many(count);
            let mut room = sorted.clear();
            room.extend_from_slice(&marks);
            sorted.renew(room);
            let mut each = sorted.each().to_vec();
            each.sort_unstable_by_key(|mark| mark.who);
            assert_eq!(each, marks);
            assert!(sorted.parts.len() <= halves(marks.len()));
            // Every end of it holds exactly those that are inside.
            for part in &sorted.parts {
                for mark in &sorted.each()[part.marks.0..part.marks.1] {
                    assert!(part.holds(mark.well.body.at));
                }
            }
            let ends = sorted.parts.iter().map(|part| part.marks.1 - part.marks.0);
            assert_eq!(ends.sum::<usize>(), marks.len());
        }
    }

    #[test]
    fn marks_move_on_with_their_stars_until_they_are_sorted_again() {
        // The nearest one is followed along its own feeler, which is a
        // curve, and all others go on as fast as they were.
        let mut marks = many(200);
        marks.push(Mark {
            path: Feeler {
                at: (3.0, 2.0),
                speed: (0.05, 0.0),
                to: (3.05, 2.05),
                then: (0.0, 0.05),
                lasts: 1.6,
            },
            gone: 0.2,
            ..mark(500, (3.01, 2.001), (0.05, 0.01), 2.0)
        });
        let sorted = Masses::new(marks.clone());
        let mut pulls = Pulls::of((3.04, 2.01), []);
        let mut seen = 0;
        sorted.sense(&mut pulls, 0.4, (|_| false, (9.0, 9.0)), |mark, far| {
            if mark.who == 500 {
                let way = plus(mark.well.later(0.4).body.at, (-3.04, -2.01));
                assert!((dot(way, way) - far).abs() < 1e-12);
                seen += 1;
            }
        });
        assert_eq!(seen, 1);
        let near = pulls.close().find(|well| well.body.mass < 2.1);
        let there = near.map_or((0.0, 0.0), |well| well.body.at);
        assert!(length(plus(there, (-3.03, -2.005))) < 1e-9, "{there:?}");
    }

    #[test]
    fn a_region_finds_the_marks_around_a_place() {
        let marks = many(600);
        let sorted = Masses::new(marks.clone());
        for (at, far) in [((3.0, 2.0), 0.4), ((0.0, 0.0), 0.7), ((5.9, 1.0), 0.05)] {
            let mut found = Vec::new();
            sorted.near(at, far, |mark, _| found.push(mark.who));
            found.sort_unstable();
            let off = |mark: &Mark| length(plus(mark.well.body.at, scaled(at, -1.0)));
            let all = marks.iter().filter(|mark| off(mark) <= far);
            assert!(found.into_iter().eq(all.map(|mark| mark.who)));
        }
    }

    #[test]
    fn two_stars_whose_feelers_cross_are_told_apart_from_those_that_miss() {
        let reach = |_: &Mark| 0.001;
        // One comes from the left and is where the other passes in a third
        // of a second.
        let still = mark(1, (0.5, 0.5), (0.0, 0.0), 1.0);
        let coming = mark(2, (0.47, 0.501), (0.1, 0.0), 1.0);
        let found = crossings(&[still, coming], 0.45, reach);
        assert_eq!(found.len(), 1);
        assert!((found[0].when - 0.3).abs() < 1e-6 && (found[0].far - 0.001).abs() < 1e-6);
        assert_eq!((found[0].one, found[0].other), (0, 1));
        // Not if there is less time, or if it passes further below.
        let none = Vec::new();
        assert_eq!(crossings(&[still, coming], 0.2, reach), none);
        let missing = mark(2, (0.47, 0.503), (0.1, 0.0), 1.0);
        assert_eq!(crossings(&[still, missing], 0.45, reach), none);
        // Whoever reaches further is met from further away.
        let wide = |mark: &Mark| if mark.who == 1 { 0.05 } else { 0.001 };
        assert_eq!(crossings(&[still, missing], 0.45, wide).len(), 1);
        // Two that go round each other end up where they never head for.
        let curve = |who: u32, side: f64| Mark {
            path: Feeler {
                at: (0.5, 0.5 + side),
                speed: (0.1, 0.0),
                to: (0.52, 0.02f64.mul_add(side, 0.5)),
                then: (0.02, -2.0 * side),
                lasts: 0.4,
            },
            ..mark(who, (0.5, 0.5 + side), (0.1, 0.0), 1.0)
        };
        let found = crossings(&[curve(1, 0.01), curve(2, -0.01)], 0.45, reach);
        assert!(found.len() == 1 && found[0].when > 0.3, "{found:?}");
        assert_eq!(crossings(&[], 0.45, reach), []);
        assert_eq!(crossings(&[still], 0.45, reach), []);
    }

    #[test]
    fn crossing_feelers_are_all_found_and_each_pair_once() {
        let mut dice = Dice::new(5);
        let marks: Vec<Mark> = (0..700)
            .map(|who| {
                let at = (0.4 * dice.roll(), 0.4 * dice.roll());
                let speed = (0.1 * dice.swing(), 0.1 * dice.swing());
                mark(who, at, speed, 1.0)
            })
            .collect();
        let reach = |mark: &Mark| {
            if mark.who.is_multiple_of(100) {
                0.03
            } else {
                0.0007
            }
        };
        let found = crossings(&marks, 0.45, reach);
        let mut truly = Vec::new();
        for (one, first) in marks.iter().enumerate() {
            for (other, second) in marks.iter().enumerate().skip(one + 1) {
                let state = |mark: &Mark| (mark.well.body.at, mark.well.speed);
                let (_, far) = crate::space::approach(state(first), state(second), 0.45);
                if far <= reach(first) + reach(second) {
                    truly.push((one, other));
                }
            }
        }
        let mut pairs: Vec<(usize, usize)> =
            found.iter().map(|cross| (cross.one, cross.other)).collect();
        pairs.sort_unstable();
        assert!(truly.len() > 100);
        assert_eq!(pairs, truly);
        let times = |pair: &[Crossing]| pair[0].when <= pair[1].when;
        assert!(found.windows(2).all(times));
    }

    /// Whether the only two stars there meet, and how.
    fn met(one: Mark, other: Mark) -> Option<Meeting> {
        let marks = [one, other];
        let found = crossings(&marks, 0.45, reach);
        let meeting = |cross: &Crossing| meets(&marks[cross.one], &marks[cross.other], cross);
        let there = found.first().and_then(meeting);
        // Whichever of them comes first, the answer is the same.
        let turned = [other, one];
        let back = crossings(&turned, 0.45, reach);
        let meeting = |cross: &Crossing| meets(&turned[cross.one], &turned[cross.other], cross);
        assert_eq!(there, back.first().and_then(meeting));
        there
    }

    #[test]
    fn two_stars_that_run_into_each_other_become_one() {
        // The lighter one comes straight for the other, far too fast for
        // the two to hold each other.
        let still = mark(1, (0.5, 0.5), (0.0, 0.0), 1.0);
        let coming = mark(2, (0.48, 0.5), (0.05, 0.0), 0.4);
        let meeting = met(still, coming).unwrap();
        assert_eq!((meeting.goes, meeting.stays), (2, 1));
        assert!((meeting.when - 0.4).abs() < 1e-6, "in {} s", meeting.when);
        // Half as fast it is not there yet.
        assert_eq!(met(still, mark(2, (0.48, 0.5), (0.025, 0.0), 0.4)), None);
        // Past it by a grain it goes on.
        assert_eq!(met(still, mark(2, (0.48, 0.506), (0.05, 0.0), 0.4)), None);
        // Two that touch stay together only if they are slow.
        let beside = 0.5 + f64::midpoint(HIT, TOUCH);
        assert!(met(still, mark(2, (0.5, beside), (0.0, 0.0), 0.4)).is_some());
        assert_eq!(met(still, mark(2, (0.5, beside), (0.05, 0.0), 0.4)), None);
    }

    #[test]
    fn a_singularity_takes_in_what_it_tears_apart_however_fast() {
        let hole = |mass: f64| Mark {
            kind: Kind::Hole,
            ..mark(9, (0.5, 0.5), (0.0, 0.0), mass)
        };
        for (weight, mass) in [
            (3.0, 0.2),
            (3.0, 9.0),
            (40.0, 1.0),
            (900.0, 0.4),
            (900.0, 12.0),
        ] {
            let by = |far: f64| mark(1, (0.48, 0.5 + far), (0.1, 0.0), mass);
            // A light one tears nothing apart that does not run into it.
            let edge = tears(weight, mass).max(HIT);
            let meeting = met(hole(weight), by(0.98 * edge)).unwrap();
            assert_eq!((meeting.goes, meeting.stays), (1, 9), "{weight} {mass}");
            assert_eq!(met(hole(weight), by(1.02 * edge)), None, "{weight} {mass}");
        }
        // Two of them become one if they whirl round each other.
        let other = |speed: f64| Mark {
            who: 3,
            ..Mark {
                kind: Kind::Hole,
                ..mark(3, (0.5, 0.51), (speed, 0.0), 40.0)
            }
        };
        let meeting = met(hole(60.0), other(0.01)).unwrap();
        assert_eq!((meeting.goes, meeting.stays), (3, 9));
        assert_eq!(met(hole(60.0), other(0.15)), None);
        // Or if they come so close that nothing gets away, however fast.
        for (weight, mass) in [(3.0, 3.0), (30.0, 4.0), (900.0, 700.0)] {
            let by = |far: f64| Mark {
                who: 3,
                kind: Kind::Hole,
                ..mark(3, (0.48, 0.5 + far), (0.1, 0.0), mass)
            };
            let near = plunge(weight, mass);
            assert!(near >= 2.0 * (horizon(weight) + horizon(mass)));
            let meeting = met(hole(weight), by(0.98 * near)).unwrap();
            assert_eq!((meeting.goes, meeting.stays), (3, 9), "{weight} {mass}");
        }
    }

    #[test]
    fn a_star_turns_aside_for_what_passes_close_and_slowly() {
        let star = mark(1, (0.5, 0.5), (0.0, 0.0), 0.4);
        let passes = |far: f64, speed: f64, mass: f64| {
            let other = mark(2, (0.495, 0.5 + far), (speed, 0.0), mass);
            let crossing = Crossing {
                one: 0,
                other: 1,
                when: 0.005 / speed,
                far,
            };
            swerves(&star, &other, &crossing)
        };
        assert!(passes(0.0015, 0.03, 0.8));
        assert!(!passes(0.0015, 0.2, 0.2) && !passes(0.03, 0.03, 0.8));
        // What is over before the other comes does not change.
        assert!(!passes(0.0015, 0.005, 0.8));
    }

    #[test]
    fn a_crowd_is_found_wherever_it_is() {
        // Spread evenly over the sky nobody is close to anybody.
        let mut marks = many(400);
        let least = |marks: &[Mark]| Masses::new(marks.to_vec()).crowded(HUDDLE, QUORUM).count();
        assert_eq!(least(&marks), 0);
        let mut dice = Dice::new(3);
        for who in 0..12 {
            let at = (
                2.0f64.mul_add(GRAIN * dice.swing(), 4.0),
                2.0f64.mul_add(GRAIN * dice.swing(), 1.0),
            );
            marks.push(mark(1000 + who, at, (0.0, 0.0), 0.4));
        }
        let sorted = Masses::new(marks.clone());
        let found = sorted.crowded(HUDDLE, QUORUM).any(|place| {
            let mut crowd = 0;
            sorted.near(place, HUDDLE, |mark, _| {
                crowd += u32::from(mark.who >= 1000);
            });
            crowd >= 8
        });
        assert!(found);
    }

    #[test]
    fn a_course_and_its_mark_agree() {
        let path = Pulls::of(
            (0.5, 0.5),
            [Well::of(
                Body {
                    at: (0.6, 0.5),
                    mass: 90.0,
                },
                (0.0, 0.0),
            )],
        )
        .venture((0.0, 0.02), SHORTEST, 3.6, SKY);
        let course = Course::along(&path, 0.1);
        assert!(length(plus(course.by(0.2).0, scaled(path.by(0.3).0, -1.0))) < 1e-12);
    }

    #[test]
    fn from_another_patch_the_near_is_seen_star_by_star_and_the_rest_as_crowds() {
        let marks: Vec<Mark> = crate::space::scatter(3000, SKY, &mut Dice::new(9))
            .into_iter()
            .zip(0..)
            .map(|(at, who)| mark(who, at, (0.0, 0.0), 0.5))
            .collect();
        let sorted = Masses::new(marks.clone());
        let corners = ((SKY.wide, 0.0), (2.0 * SKY.wide, SKY.tall));
        let crowd = |well: Well| Mark {
            who: u32::MAX,
            well,
            ..Mark::default()
        };
        let seen = sorted.seen(corners, crowd);
        // Nothing is missing and nothing counts twice.
        let all: f64 = seen.iter().map(|mark| mark.well.body.mass).sum();
        assert!((all - 1500.0).abs() < 1e-6, "{all}");
        assert!(seen.len() < 900, "{}", seen.len());
        let near = |mark: &&Mark| SKY.wide - mark.well.body.at.0 < 0.03;
        let each = seen.iter().filter(|mark| mark.who != u32::MAX);
        assert_eq!(each.filter(near).count(), marks.iter().filter(near).count());
        // It pulls as it would if every star was there.
        for at in [(SKY.wide + 0.02, 0.5), (SKY.wide + 0.5, 0.1)] {
            let pull = |marks: &[Mark]| {
                let pulls = marks.iter().map(|mark| mark.well.field(at));
                pulls.fold((0.0, 0.0), plus)
            };
            let (truly, felt) = (pull(&marks), pull(&seen));
            let off = length(plus(felt, scaled(truly, -1.0))) / length(truly);
            assert!(off < 0.02, "{off} at {at:?}");
        }
    }
}
