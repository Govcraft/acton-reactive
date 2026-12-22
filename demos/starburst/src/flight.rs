//! What pulls on a star, and the feeler it puts out ahead of itself.
//!
//! A star senses the sky once and then plans its way through everything it
//! felt. What it says of that way is a feeler: a curve from where it is to
//! where it will next say something. Until then the star, its region and
//! the page all know where it is without a word between them.

use crate::space::{
    apart, approach, dot, dragged, halo, length, plus, scaled, sinks, Body, Extent, Gathering,
    Point, Well, GRAIN, GRAVITY, LIGHT,
};
use core::ops::AddAssign;

/// How far off its true way a star may be drawn between the two ends of its
/// feeler. That is about half a pixel.
const ASTRAY: f64 = 3e-4;

/// The same for a star that goes round another one, as a share of how far
/// apart the two are. Each works with the feeler of the other, so what that
/// is off by adds up from turn to turn.
const CLOSELY: f64 = 0.02;

/// How far a star may end up from where it would have if it had followed
/// every body, and not only those that matter most to it.
const ROUGH: f64 = 1e-3;

/// How many of the bodies that pull on a star it follows one by one.
pub const FOLLOWED: usize = 8;

/// How much of a turn past what pulls the hardest a star works out at once,
/// in radians.
const TURN: f64 = 0.35;

/// How many times as heavy as the star itself another one may be that goes
/// round it as much as the other way round.
const EVEN: f64 = 8.0;

/// A feeler: the way a star takes until it says so again.
///
/// The star puts it out ahead of itself and moves along it. Whoever has
/// seen it knows where the star is at every moment without asking, and where
/// two of them cross the stars will meet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Feeler {
    /// Where the star sets out, and how fast.
    pub at: Point,
    pub speed: Point,
    /// Where it is at the end, and how fast then.
    pub to: Point,
    pub then: Point,
    /// How many seconds it takes.
    pub lasts: f64,
}

impl Feeler {
    /// The way of something that nothing pulls on.
    pub fn straight(at: Point, speed: Point, lasts: f64) -> Self {
        let lasts = lasts.max(0.0);
        Self {
            at,
            speed,
            to: plus(at, scaled(speed, lasts)),
            then: speed,
            lasts,
        }
    }

    /// Where the star is so many seconds after it set out, and how fast.
    pub fn by(&self, since: f64) -> (Point, Point) {
        Course::along(self, 0.0).by(since)
    }
}

/// A feeler made ready to be looked up again and again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Course {
    // The one curve of the third degree with the two ends of the feeler,
    // by the powers of the time since it began.
    powers: [Point; 4],
    // Past its end the star goes straight on from here.
    to: Point,
    then: Point,
    lasts: f64,
    // How much of it is over at the moment that is counted from.
    gone: f64,
}

impl Course {
    /// The way of a star that is `gone` seconds into its feeler.
    pub fn along(path: &Feeler, gone: f64) -> Self {
        let share = 1.0 / path.lasts.max(1e-9);
        let whole = scaled(plus(path.to, scaled(path.at, -1.0)), share);
        let both = plus(path.speed, path.then);
        let square = plus(scaled(whole, 3.0), scaled(plus(both, path.speed), -1.0));
        let cube = plus(both, scaled(whole, -2.0));
        Self {
            powers: [
                path.at,
                path.speed,
                scaled(square, share),
                scaled(cube, share * share),
            ],
            to: path.to,
            then: path.then,
            lasts: path.lasts,
            gone,
        }
    }

    /// How many seconds from now it ends.
    fn ends(&self) -> f64 {
        self.lasts - self.gone
    }

    /// Where it is `seconds` from now, and how fast.
    pub fn by(&self, seconds: f64) -> (Point, Point) {
        let since = self.gone + seconds;
        if since >= self.lasts {
            let on = scaled(self.then, since - self.lasts);
            return (plus(self.to, on), self.then);
        }
        let since = since.max(0.0);
        let [at, speed, square, cube] = self.powers;
        let bend = plus(square, scaled(cube, since));
        let steep = plus(scaled(square, 2.0), scaled(cube, 3.0 * since));
        (
            plus(at, scaled(plus(speed, scaled(bend, since)), since)),
            plus(speed, scaled(steep, since)),
        )
    }
}

/// How a pull changes from place to place: what it gains along each axis
/// for every unit of length that a body moves.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Slope {
    xx: f64,
    xy: f64,
    yy: f64,
}

impl Slope {
    /// How much another place this far off is pulled otherwise.
    fn along(self, way: Point) -> Point {
        (dot((self.xx, self.xy), way), dot((self.xy, self.yy), way))
    }

    /// No less than what it changes along any way.
    fn steepest(self) -> f64 {
        self.xx.abs().max(self.yy.abs()) + self.xy.abs()
    }
}

impl AddAssign for Slope {
    fn add_assign(&mut self, other: Self) {
        self.xx += other.xx;
        self.xy += other.xy;
        self.yy += other.yy;
    }
}

/// A body that a star follows on its way.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Followed {
    // How hard it pulls when it is closest.
    strength: f64,
    now: Well,
    course: Course,
}

/// Everything that pulls on a star, as it feels it where it is.
///
/// It follows the bodies that matter most to it one by one, each along its
/// own feeler. The rest is a field without sudden turns. How hard that
/// pulls right here, and how it changes from place to place and with time,
/// is all it takes to know it as far as the next feeler reaches.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pulls {
    // Where the star felt it, how heavy and how fast it was, and how many
    // seconds ahead it looks.
    at: Point,
    mass: f64,
    speed: Point,
    ahead: f64,
    // How much the field changes its speed in a second, and how that
    // changes from place to place and in a second.
    steady: Point,
    slope: Slope,
    drift: Point,
    // How quickly that stops being true.
    rough: Point,
    bodies: [Followed; FOLLOWED],
    followed: usize,
    // How much of its speed it loses in a second.
    drag: f64,
    // The cluster it is among, if it is heavy enough for the lighter
    // stars there to slow it down.
    among: Option<Gathering>,
}

impl Pulls {
    /// Nothing yet, for a star with this place, mass and speed that looks
    /// `ahead` so many seconds.
    pub fn on(star: Body, speed: Point, ahead: f64) -> Self {
        Self {
            at: star.at,
            mass: star.mass,
            speed,
            ahead,
            ..Self::default()
        }
    }

    /// What these make up together for a star at rest at this place.
    pub fn of(at: Point, wells: impl IntoIterator<Item = Well>) -> Self {
        let mut pulls = Self::on(Body { at, mass: 0.0 }, (0.0, 0.0), 0.0);
        for well in wells {
            pulls.heed(well, || {
                Course::along(&Feeler::straight(well.body.at, well.speed, 0.0), 0.0)
            });
        }
        pulls
    }

    /// Where the star feels all this.
    pub const fn place(&self) -> Point {
        self.at
    }

    /// The bodies it follows.
    pub fn close(&self) -> impl Iterator<Item = Well> + '_ {
        self.bodies.iter().take(self.followed).map(|body| body.now)
    }

    /// Takes in a body, which the star follows if few others matter more.
    ///
    /// What counts is how hard it pulls when it is closest. What the star is
    /// going to pass by is close, however far off that still is.
    pub fn heed(&mut self, now: Well, course: impl FnOnce() -> Course) {
        let (_, far) = approach((self.at, self.speed), (now.body.at, now.speed), self.ahead);
        let strength = now.body.mass / dot((far, now.soft), (far, now.soft)).max(1e-12);
        let taken = |course| Followed {
            strength,
            now,
            course,
        };
        if let Some(free) = self.bodies.get_mut(self.followed) {
            *free = taken(course());
            self.followed += 1;
            return;
        }
        let weakest = self
            .bodies
            .iter_mut()
            .min_by(|a, b| a.strength.total_cmp(&b.strength))
            .filter(|weakest| weakest.strength < strength);
        let rest = weakest.map_or(now, |weakest| {
            core::mem::replace(weakest, taken(course())).now
        });
        self.gather(rest);
    }

    /// Adds a body to the field that is far off, or light.
    pub fn gather(&mut self, well: Well) {
        let way = plus(well.body.at, scaled(self.at, -1.0));
        let far = dot(way, way);
        // The star may come much closer to one it does not follow than it
        // is now, so the pull of that may not be sharp.
        let soft = if far < 4.0 * GRAIN * GRAIN {
            well.soft.max(GRAIN)
        } else {
            well.soft
        };
        let square = dot((far, soft), (1.0, soft)).max(1e-12);
        let hold = GRAVITY * well.body.mass.max(0.0) / (square * square.sqrt());
        let bow = scaled(way, 3.0 * hold / square);
        let (across, down) = (bow.0 * way.0, bow.1 * way.1);
        let slope = Slope {
            xx: across - hold,
            xy: bow.0 * way.1,
            yy: down - hold,
        };
        let passing = plus(well.speed, scaled(self.speed, -1.0));
        self.steady = plus(self.steady, scaled(way, hold));
        self.slope += slope;
        self.drift = plus(self.drift, scaled(slope.along(well.speed), -1.0));
        let quick = hold * dot(passing, passing) / square;
        self.rough = plus(self.rough, scaled(way, quick));
    }

    /// Adds what all of space does to the star: the dark matter pulls it to
    /// the middle and slows it, and the expansion makes up for what a sky
    /// of so much mass `in_all` would pull there.
    pub fn space(&mut self, sky: Extent, in_all: f64) {
        let pull = |at: Point| plus(halo(at, sky), apart(at, sky, in_all));
        // How much that changes across a hair is how much it changes from
        // place to place.
        let hair = 1e-4;
        let gains = |way: Point| {
            let before = pull(plus(self.at, scaled(way, -hair)));
            let behind = pull(plus(self.at, scaled(way, hair)));
            scaled(plus(behind, scaled(before, -1.0)), 0.5 / hair)
        };
        let (across, down) = (gains((1.0, 0.0)), gains((0.0, 1.0)));
        self.steady = plus(self.steady, pull(self.at));
        self.slope += Slope {
            xx: across.0,
            xy: f64::midpoint(across.1, down.0),
            yy: down.1,
        };
        self.drag += dragged(self.at, sky, self.mass);
    }

    /// Lets the lighter stars of a cluster slow the star if it is a heavy
    /// one among them.
    pub fn stir(&mut self, hub: Gathering) {
        self.among = (sinks(self.mass) > 0.0).then_some(hub);
    }

    /// The one body that the star and it go round each other with, if there
    /// is one: it holds the star harder than anything else could tear at
    /// the two, and is not so heavy that it would not notice.
    fn mate(&self) -> Option<usize> {
        let mut mate = None;
        let (mut most, mut next) = (0.0, self.slope.steepest());
        for (nth, body) in self.bodies.iter().take(self.followed).enumerate() {
            let way = plus(body.now.body.at, scaled(self.at, -1.0));
            let square = dot((dot(way, way), body.now.soft), (1.0, body.now.soft));
            let hold = GRAVITY * body.now.body.mass / (square * square.sqrt()).max(1e-12);
            if hold > most {
                next = most.max(next);
                (most, mate) = (hold, Some(nth));
            } else {
                next = next.max(hold);
            }
        }
        let light = |nth: &usize| {
            let body = self.bodies.get(*nth);
            body.is_some_and(|body| body.now.body.mass < EVEN * self.mass)
        };
        mate.filter(light).filter(|_| most > next)
    }

    /// How the star moves on from this place and speed, some `seconds`
    /// from when it felt all this.
    ///
    /// The feeler of its mate may be over by then. That the mate went
    /// straight on would tear the two apart, so the star works out the way
    /// of both.
    fn bend(&self, own: Moving, mate: Moving, mated: Option<usize>, seconds: f64) -> Flight {
        let (at, speed) = (own.at, own.speed);
        let off = plus(at, scaled(self.at, -1.0));
        let field = plus(self.slope.along(off), scaled(self.drift, seconds));
        let mut bend = plus(plus(self.steady, field), scaled(speed, -self.drag));
        let mut quickest = self.slope.steepest();
        let mut turning = quickest * length(bend);
        let (mut mate, mut between) = (mate, (0.0, 0.0));
        for (nth, body) in self.bodies.iter().take(self.followed).enumerate() {
            let known = seconds <= body.course.ends();
            let (there, pace) = if mated == Some(nth) && !known {
                (mate.at, mate.speed)
            } else {
                body.course.by(seconds)
            };
            let way = plus(there, scaled(at, -1.0));
            let passing = plus(pace, scaled(speed, -1.0));
            let soft = body.now.soft;
            let square = dot((dot(way, way), soft), (1.0, soft)).max(1e-12);
            let far = square.sqrt();
            let hold = GRAVITY * body.now.body.mass.max(0.0) / (square * far);
            let quick = hold + dot(passing, passing) / square;
            quickest = quickest.max(quick);
            let turn = hold * far * quick;
            turning += turn;
            let pull = scaled(way, hold);
            if mated == Some(nth) {
                (mate.at, mate.speed) = (there, pace);
                between = pull;
                // Both fall alike through what pulls on both.
                let share = self.mass / body.now.body.mass.max(1e-9);
                mate.bend = scaled(pull, -share);
            } else {
                bend = plus(bend, pull);
            }
        }
        if let Some(hub) = self.among {
            let star = Body {
                at,
                mass: self.mass,
            };
            bend = plus(bend, hub.later(seconds).wake(star, speed));
        }
        mate.bend = plus(mate.bend, bend);
        Flight {
            own: Moving {
                at,
                speed,
                bend: plus(bend, between),
            },
            mate,
            quickest,
            turning,
        }
    }

    /// One step along the way of a star, as Runge, Kutta and Nyström take
    /// it: the pull halfway counts four times, because that is where most
    /// of the step is.
    fn step(&self, from: &Flight, mated: Option<usize>, gone: f64, step: f64) -> Flight {
        let half = step / 2.0;
        let (own, mate) = (from.own, from.mate);
        let on = |bends: &Flight, time: f64| {
            let own = own.on(bends.own.bend, time);
            self.bend(own, mate.on(bends.mate.bend, time), mated, gone + time)
        };
        let middle = on(from, half);
        let last = on(&middle, step);
        let own = own.through(middle.own.bend, last.own.bend, step);
        let mate = mate.through(middle.mate.bend, last.mate.bend, step);
        let next = self.bend(own, mate, mated, gone + step);
        Flight {
            quickest: next.quickest.max(middle.quickest),
            turning: next.turning.max(middle.turning),
            ..next
        }
    }

    /// The feeler of a star that sets out from where it felt all this, at
    /// this speed.
    ///
    /// It reaches as far ahead as one curve is true to the way of the star,
    /// but no less than `least` and no more than `most` seconds, and not
    /// beyond the edge of the sky. Out where little happens to a star it is
    /// long. Close to something heavy it is short, so a star says more often
    /// where it is the more happens to it.
    pub fn venture(&self, speed: Point, least: f64, most: f64, sky: Extent) -> Feeler {
        // Enough for the longest way, whatever is close to it.
        const STEPS: u32 = 400;
        let (at, speed) = rebound(self.at, tempered(speed), sky);
        let mated = self.mate();
        let mate = mated.and_then(|nth| self.bodies.get(nth));
        // A step ends where the feeler of its mate does.
        let known = mate.map_or(0.0, |mate| mate.course.ends());
        let own = Moving {
            at,
            speed,
            ..Moving::default()
        };
        let mate = mate.map_or(own, |mate| {
            let (at, speed) = mate.course.by(0.0);
            Moving { at, speed, ..own }
        });
        let mut flight = self.bend(own, mate, mated, 0.0);
        // Both kinds of error grow with the fourth power of the time. Drawn
        // as one curve the way is off by a part in 384 of how quickly the
        // pull changes, and what the field leaves out counts for a quarter.
        let mut worst = (384.0 * ASTRAY / 4.0 / ROUGH) * length(self.rough);
        let astray = mated.map_or(ASTRAY, |_| {
            ASTRAY.min(CLOSELY * length(plus(mate.at, scaled(at, -1.0))))
        });
        let mut gone = 0.0;
        for _ in 0..STEPS {
            worst = worst.max(flight.turning);
            let limit = (384.0 * astray / worst.max(1e-12)).sqrt().sqrt();
            let left = limit.max(least).min(most) - gone;
            if left < 1e-6 {
                break;
            }
            let left = if known - gone > 1e-6 {
                left.min(known - gone)
            } else {
                left
            };
            let mut step = (TURN / flight.quickest.sqrt().max(1e-9)).min(left);
            let mut next = self.step(&flight, mated, gone, step);
            // What counts is the pull halfway. Judged by where a step
            // begins, the way in and the way out would differ, and the
            // energy with them.
            if step * step * next.quickest > 1.5 * TURN * TURN {
                step = TURN / next.quickest.sqrt();
                next = self.step(&flight, mated, gone, step);
            }
            let share = inside(flight.own.at, next.own.at, sky);
            if share < 1.0 {
                step *= share;
                next = self.step(&flight, mated, gone, step);
                let (x, y) = next.own.at;
                next.own.at = (x.clamp(0.0, sky.wide), y.clamp(0.0, sky.tall));
            }
            gone += step;
            flight = next;
            if share < 1.0 {
                break;
            }
        }
        Feeler {
            at,
            speed,
            to: flight.own.at,
            then: flight.own.speed,
            lasts: gone.max(1e-3),
        }
    }
}

/// Where something is on its way, how fast it moves, and how much that
/// changes in a second.
#[derive(Clone, Copy, Debug, Default)]
struct Moving {
    at: Point,
    speed: Point,
    bend: Point,
}

impl Moving {
    /// Where it is after some time if it is pulled like this until then.
    fn on(self, bend: Point, time: f64) -> Self {
        let pace = plus(self.speed, scaled(bend, time / 2.0));
        Self {
            at: plus(self.at, scaled(pace, time)),
            speed: plus(self.speed, scaled(bend, time)),
            bend,
        }
    }

    /// Where it is after a step, given how it is pulled halfway and at the
    /// end.
    fn through(self, middle: Point, last: Point, step: f64) -> Self {
        let whole = plus(self.bend, scaled(middle, 2.0));
        let sum = plus(plus(whole, scaled(middle, 2.0)), last);
        let pace = plus(self.speed, scaled(whole, step / 6.0));
        Self {
            at: plus(self.at, scaled(pace, step)),
            speed: tempered(plus(self.speed, scaled(sum, step / 6.0))),
            bend: last,
        }
    }
}

/// How far a star has worked out its way.
#[derive(Clone, Copy, Debug, Default)]
struct Flight {
    own: Moving,
    // The one it goes round with, if there is one.
    mate: Moving,
    // The square of how many radians a second it goes past what it passes
    // the quickest.
    quickest: f64,
    // How quickly the change itself changes.
    turning: f64,
}

/// This speed, or that of light if it is more.
fn tempered(speed: Point) -> Point {
    let square = dot(speed, speed);
    if square > LIGHT * LIGHT {
        scaled(speed, LIGHT / square.sqrt())
    } else {
        speed
    }
}

/// Turns something back that is at an edge of the sky and would leave it.
pub fn rebound(at: Point, speed: Point, sky: Extent) -> (Point, Point) {
    let turned = |at: f64, speed: f64, side: f64| {
        if at <= 0.0 {
            (0.0, speed.abs())
        } else if at >= side {
            (side, -speed.abs())
        } else {
            (at, speed)
        }
    };
    let (x, vx) = turned(at.0, speed.0, sky.wide);
    let (y, vy) = turned(at.1, speed.1, sky.tall);
    ((x, y), (vx, vy))
}

/// Which share of the way from a place inside the sky to another is
/// inside it.
fn inside(from: Point, to: Point, sky: Extent) -> f64 {
    let share = |from: f64, to: f64, side: f64| {
        let edge = to.clamp(0.0, side);
        if (edge - to).abs() > 0.0 {
            ((edge - from) / (to - from)).clamp(0.0, 1.0)
        } else {
            1.0
        }
    };
    share(from.0, to.0, sky.wide).min(share(from.1, to.1, sky.tall))
}

#[cfg(test)]
mod tests {
    use super::{rebound, Course, Feeler, Moving, Pulls, ASTRAY, FOLLOWED};
    use crate::space::{
        apart, dot, dragged, halo, length, plus, scaled, sinks, span, spiral, spirals, Body,
        Extent, Gathering, Point, Well, COMMON, GRAVITY, SHORTEST, SPIRAL,
    };
    use core::f64::consts::TAU;

    const SKY: Extent = Extent {
        wide: 1.6,
        tall: 1.0,
    };

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn well(x: f64, y: f64, mass: f64) -> Well {
        Well {
            body: Body { at: (x, y), mass },
            soft: 0.01,
            speed: (0.0, 0.0),
        }
    }

    fn off(one: Point, other: Point) -> f64 {
        length(plus(one, scaled(other, -1.0)))
    }

    /// The way of a star through what pulls on it, feeler after feeler, as
    /// each begins. `pulls` says what that is at a time.
    fn follow(
        (mut at, mut speed): (Point, Point),
        until: f64,
        pulls: impl Fn(Point, Point, f64) -> Pulls,
    ) -> Vec<(f64, Feeler)> {
        let (mut way, mut now) = (Vec::new(), 0.0_f64);
        while now.total_cmp(&until).is_lt() {
            let path = pulls(at, speed, now).venture(speed, SHORTEST, 3.6, SKY);
            way.push((now, path));
            now += path.lasts;
            (at, speed) = (path.to, path.then);
        }
        way
    }

    /// Nothing that pulls on a star of this mass, yet.
    fn free(at: Point, mass: f64, speed: Point) -> Pulls {
        Pulls::on(Body { at, mass }, speed, 3.6)
    }

    /// How much a star at rest changes its speed in a second.
    fn bends(pulls: &Pulls, at: Point, seconds: f64) -> Point {
        let own = Moving {
            at,
            ..Moving::default()
        };
        pulls.bend(own, own, None, seconds).own.bend
    }

    fn towards(at: Point, speed: Point, wells: &[Well]) -> Pulls {
        let mut pulls = free(at, 0.0, speed);
        for well in wells {
            pulls.heed(*well, || {
                Course::along(&Feeler::straight(well.body.at, well.speed, 0.0), 0.0)
            });
        }
        pulls
    }

    #[test]
    fn a_feeler_begins_and_ends_where_it_says() {
        let path = Feeler {
            at: (0.1, 0.2),
            speed: (0.03, 0.0),
            to: (0.15, 0.24),
            then: (0.02, 0.05),
            lasts: 1.5,
        };
        let (at, speed) = path.by(0.0);
        assert!(off(at, path.at) < 1e-12 && off(speed, path.speed) < 1e-12);
        let (at, speed) = path.by(1.5 - 1e-9);
        assert!(off(at, path.to) < 1e-9 && off(speed, path.then) < 1e-8);
        // Past its end it goes straight on, and before it began it was
        // where it began.
        let (at, speed) = path.by(2.5);
        assert!(off(at, (0.17, 0.29)) < 1e-12 && speed == path.then);
        assert_eq!(path.by(-1.0).0, path.at);
        // The speed is how the place changes, all along.
        for nth in 1..15u32 {
            let time = f64::from(nth) * 0.1;
            let step = plus(path.by(time + 1e-5).0, scaled(path.by(time - 1e-5).0, -1.0));
            assert!(off(scaled(step, 5e4), path.by(time).1) < 1e-6);
        }
        // Looked up from halfway, it is the same feeler.
        let course = Course::along(&path, 0.7);
        assert!(off(course.by(0.4).0, path.by(1.1).0) < 1e-12);
        let straight = Feeler::straight((0.1, 0.1), (0.01, 0.02), 2.0);
        assert!(off(straight.by(1.0).0, (0.11, 0.12)) < 1e-12);
        assert!(off(straight.by(5.0).0, (0.15, 0.2)) < 1e-12);
    }

    #[test]
    fn a_star_follows_what_matters_most_and_feels_the_rest_as_a_field() {
        let at = (0.8, 0.5);
        let wells: Vec<Well> = (1..=20u32)
            .map(|nth| well(f64::from(nth).mul_add(0.03, 0.8), 0.5, 10.0))
            .collect();
        let pulls = Pulls::of(at, wells.iter().rev().copied());
        assert_eq!(pulls.close().count(), FOLLOWED);
        assert!(wells[..FOLLOWED]
            .iter()
            .all(|near| pulls.close().any(|close| close == *near)));
        // None is lost.
        let all: f64 = wells.iter().map(|well| well.field(at).0 * GRAVITY).sum();
        assert!(close(bends(&pulls, at, 0.0).0, all) && pulls.steady.0 > 0.0);
        assert_eq!(bends(&Pulls::of(at, []), at, 1.0), (0.0, 0.0));
        // What a star will pass by matters, even if something as heavy is
        // nearer now.
        let passed = well(0.86, 0.5, 1.0);
        let others = (1..=12u32).map(|nth| well(0.8, f64::from(nth).mul_add(0.002, 0.53), 1.0));
        let wells: Vec<Well> = others.chain([passed]).collect();
        let still = Pulls::of(at, wells.iter().copied());
        assert!(!still.close().any(|close| close == passed));
        let going = towards(at, (0.02, 0.0), &wells);
        assert!(going.close().any(|close| close == passed));
    }

    #[test]
    fn a_field_is_true_a_little_way_off_and_a_little_later() {
        let at = (0.8, 0.5);
        let far = [(0.95, 0.45), (0.7, 0.7), (0.62, 0.38)].map(|(x, y)| Well {
            speed: (0.01, -0.02),
            ..well(x, y, 80.0)
        });
        let mut field = free(at, 0.0, (0.0, 0.0));
        for well in &far {
            field.gather(*well);
        }
        assert_eq!(field.close().count(), 0);
        let there = (0.805, 0.496);
        let truly = far
            .iter()
            .fold((0.0, 0.0), |sum, well| well.later(0.5).adds(sum, there));
        let felt = bends(&field, there, 0.5);
        assert!(
            off(felt, truly) < 0.02 * length(truly),
            "{felt:?} {truly:?}"
        );
        // Without the slope and the drift it is far less so.
        assert!(off(field.steady, truly) > 0.05 * length(truly));
        // The same goes for the dark matter and for the expansion.
        let mut space = free(at, 0.0, (0.0, 0.0));
        space.space(SKY, 4000.0);
        let truly = plus(halo(there, SKY), apart(there, SKY, 4000.0));
        let felt = bends(&space, there, 0.0);
        assert!(
            off(felt, truly) < 1e-3 * length(truly),
            "{felt:?} {truly:?}"
        );
    }

    #[test]
    fn a_star_keeps_its_energy_and_its_way_round_on_a_long_orbit() {
        let heavy = Well::of(well(0.8, 0.5, 200.0).body, (0.0, 0.0));
        let start = (0.9, 0.5);
        let circle = heavy.orbit(start).1;
        let energy = |at: Point, speed: Point| {
            let far = span(at, heavy.body.at).hypot(heavy.soft);
            dot(speed, speed) / 2.0 - GRAVITY * 200.0 / far
        };
        let round = |at: Point, speed: Point| {
            let (x, y) = (at.0 - 0.8, at.1 - 0.5);
            x.mul_add(speed.1, -y * speed.0)
        };
        // Far too slow for a circle, it falls close past the middle and
        // comes back out as far as it was, however uneven its beats are.
        let from = (start, (0.0, 0.35 * circle));
        let (first, spin) = (energy(from.0, from.1), round(from.0, from.1));
        let way = follow(from, 300.0, |at, speed, _| towards(at, speed, &[heavy]));
        let (mut least, mut most) = (f64::MAX, 0.0f64);
        for (now, path) in &way {
            let far = span(path.at, heavy.body.at);
            (least, most) = (least.min(far), most.max(far));
            let (kept, turned) = (energy(path.at, path.speed), round(path.at, path.speed));
            assert!((kept / first - 1.0).abs() < 0.02, "after {now} s");
            assert!((turned / spin - 1.0).abs() < 0.02, "after {now} s");
        }
        assert!(
            least < 0.03 && most > 0.095 && most < 0.105,
            "{least} {most}"
        );
        // It says so far less often than ten times a second, and most often
        // when it is closest.
        assert!(way.len() < 600, "{} feelers", way.len());
        let lasts = |near: bool| {
            let some = way
                .iter()
                .filter(|(_, path)| (span(path.at, heavy.body.at) < 0.04) == near);
            some.map(|(_, path)| path.lasts).fold(0.0, f64::max)
        };
        assert!(lasts(true) < 0.7 * lasts(false));
    }

    #[test]
    fn a_feeler_is_never_far_from_the_true_way() {
        // The longest feelers there are, held against ones that are hardly
        // longer than a step.
        let heavy = Well::of(well(0.8, 0.5, 300.0).body, (0.004, 0.0));
        let other = Well::of(well(0.86, 0.55, 40.0).body, (0.0, -0.01));
        let from = ((0.9, 0.5), (0.0, 0.03));
        let pulls = towards(from.0, from.1, &[heavy, other]);
        let path = pulls.venture(from.1, SHORTEST, 3.6, SKY);
        assert!(path.lasts > 0.5 && path.lasts < 3.6, "{}", path.lasts);
        let (mut at, mut speed, mut now) = (from.0, from.1, 0.0_f64);
        while now.total_cmp(&path.lasts).is_lt() {
            let wells = [heavy.later(now), other.later(now)];
            let next = towards(at, speed, &wells).venture(speed, 0.02, 0.02, SKY);
            (at, speed, now) = (next.to, next.then, now + next.lasts);
            let far = off(path.by(now).0, at);
            assert!(far < 2.0 * ASTRAY, "{far} away after {now} s");
        }
    }

    #[test]
    fn a_star_without_a_pull_says_so_once_in_a_long_while() {
        let free = free((0.1, 0.5), 1.0, (0.05, 0.0));
        let path = free.venture((0.05, 0.0), SHORTEST, 3.6, SKY);
        assert!(close(path.lasts, 3.6) && close(path.to.0, 0.28));
        assert!(close(path.then.0, 0.05) && close(path.to.1, 0.5));
        // Never past the swiftest drift.
        let path = free.venture((50.0, 0.0), SHORTEST, 1.0, SKY);
        assert!(close(path.speed.0, 0.2));
    }

    #[test]
    fn a_star_turns_back_at_the_edges() {
        let path = free((1.5, 0.5), 1.0, (0.1, 0.02)).venture((0.1, 0.02), SHORTEST, 3.6, SKY);
        // Its feeler ends at the edge, and the next one comes back.
        assert!(close(path.lasts, 1.0) && close(path.to.0, 1.6) && close(path.to.1, 0.52));
        let back = free(path.to, 1.0, path.then).venture(path.then, SHORTEST, 3.6, SKY);
        assert!(close(back.speed.0, -0.1) && close(back.speed.1, 0.02));
        assert!(back.to.0 < 1.3 && back.lasts > 3.0);
        assert_eq!(
            rebound((0.0, 0.4), (-0.1, 0.1), SKY),
            ((0.0, 0.4), (0.1, 0.1))
        );
        assert_eq!(
            rebound((0.3, 1.2), (0.1, 0.1), SKY),
            ((0.3, 1.0), (0.1, -0.1))
        );
        assert_eq!(rebound((0.3, 0.2), (0.1, 0.1), SKY).1, (0.1, 0.1));
    }

    #[test]
    fn a_star_goes_round_a_cluster_that_moves() {
        // Both move alike, so to the star the cluster stands still.
        let heavy = Well {
            speed: (0.02, 0.01),
            ..well(0.3, 0.3, 200.0)
        };
        let from = ((0.36, 0.3), heavy.orbit((0.36, 0.3)));
        let way = follow(from, 24.0, |at, speed, now| {
            towards(at, speed, &[heavy.later(now)])
        });
        for (now, path) in way {
            let far = span(path.at, heavy.later(now).body.at);
            assert!((far - 0.06).abs() < 0.002, "it is {far} away at {now} s");
        }
    }

    #[test]
    fn a_star_at_orbital_speed_goes_round_and_comes_back() {
        let heavy = well(0.8, 0.5, 130.0);
        let start = (0.85, 0.5);
        let speed = heavy.orbit(start);
        // Straight across the way to the well, anticlockwise.
        assert!(close(speed.0, 0.0) && speed.1 > 0.0);
        assert_eq!(heavy.orbit((0.8, 0.5)), (0.0, 0.0));
        let turn = TAU * 0.05 / speed.1;
        assert!(turn > 5.0 && turn < 60.0, "a turn takes {turn} s");
        let way = follow((start, speed), turn, |at, speed, _| {
            towards(at, speed, &[heavy])
        });
        for (now, path) in &way {
            // All along each feeler, not only where it begins.
            for part in 0..5u32 {
                let far = span(path.by(f64::from(part) * path.lasts / 5.0).0, (0.8, 0.5));
                assert!((far - 0.05).abs() < 0.0008, "{far} away at {now} s");
            }
        }
        // It takes a few words to say all of a turn.
        assert!((5..20).contains(&way.len()), "{} feelers", way.len());
        let (began, last) = way[way.len() - 1];
        assert!(span(last.by(turn - began).0, start) < 0.002);
    }

    #[test]
    fn a_star_passing_close_to_something_heavy_is_not_thrown_about() {
        // Through the middle of a hundred suns and out the other side: it
        // comes out no faster than it went in.
        let heavy = Well::of(well(0.8, 0.5, 100.0).body, (0.0, 0.0));
        let start = (0.74, 0.503);
        let mut fastest = 0.0f64;
        for (_, path) in follow((start, (0.0, 0.0)), 60.0, |at, speed, _| {
            towards(at, speed, &[heavy])
        }) {
            fastest = fastest.max(length(path.speed));
            let far = span(path.at, heavy.body.at);
            assert!(far < 1.02 * span(start, heavy.body.at), "it got {far} away");
        }
        assert!(fastest > 0.03 && fastest < 0.12, "it reached {fastest}");
    }

    #[test]
    fn two_stars_that_know_each_others_feelers_go_round_each_other() {
        // Half a grain apart, each planned with the feeler the other had
        // put out before.
        let body = |x: f64| Body {
            at: (x, 0.5),
            mass: 0.5,
        };
        let (one, other) = (body(0.798), body(0.802));
        let circle = Well::of(other, (0.0, 0.0)).orbit(one.at).1 * 0.5f64.sqrt();
        let mut ways = [
            (0.0, Feeler::straight(one.at, (0.0, circle), 0.0)),
            (0.0, Feeler::straight(other.at, (0.0, -circle), 0.0)),
        ];
        let apart = |ways: &[(f64, Feeler); 2], now: f64| {
            span(
                ways[0].1.by(now - ways[0].0).0,
                ways[1].1.by(now - ways[1].0).0,
            )
        };
        let mut beats = 0;
        let (mut least, mut most) = (f64::MAX, 0.0f64);
        while beats < 200 {
            let ends = |(from, path): &(f64, Feeler)| from + path.lasts;
            let next = usize::from(ends(&ways[1]) < ends(&ways[0]));
            let now = ends(&ways[next]);
            let (at, speed) = (ways[next].1.to, ways[next].1.then);
            let (from, path) = ways[1 - next];
            let (there, pace) = path.by(now - from);
            let mut pulls = free(at, 0.5, speed);
            pulls.heed(
                Well::of(
                    Body {
                        at: there,
                        mass: 0.5,
                    },
                    pace,
                ),
                || Course::along(&path, now - from),
            );
            ways[next] = (now, pulls.venture(speed, SHORTEST, 3.6, SKY));
            beats += 1;
            let far = apart(&ways, now);
            (least, most) = (least.min(far), most.max(far));
        }
        assert!(least > 0.0025 && most < 0.007, "{least} to {most}");
    }

    #[test]
    fn only_a_heavy_body_sinks_to_the_middle_of_its_cluster() {
        assert!(close(sinks(COMMON), 0.0) && sinks(200.0) < 1.0);
        let turning = Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass: 100.0,
            },
            speed: (0.01, 0.0),
            radius: 0.05,
            turning: 1.0,
        };
        let at = (0.55, 0.5);
        let light = Body { at, mass: COMMON };
        assert!(length(turning.wake(light, (0.3, 0.2))) < 1e-12);
        // A light giant among many is slowed less than a singularity that
        // makes up much of its cluster.
        let push = |mass: f64| length(turning.wake(Body { at, mass }, turning.speed));
        assert!(push(4.0) < 0.4 * push(20.0), "{} {}", push(4.0), push(20.0));
        // Where all go round, it goes round with them.
        let along = turning.wake(Body { at, mass: 50.0 }, turning.well().orbit(at));
        assert!(length(along) < 1e-12);
        // Where they do not, it gives up its way round and falls in, and
        // stays with the cluster wherever that goes.
        let hub = Gathering {
            turning: 0.0,
            ..turning
        };
        let from = (at, turning.well().orbit(at));
        let way = follow(from, 50.0, |at, speed, now| {
            let hub = hub.later(now);
            let mut pulls = free(at, 50.0, speed);
            pulls.gather(hub.well());
            pulls.stir(hub);
            pulls
        });
        let (now, last) = way[way.len() - 1];
        let far = span(last.at, hub.later(now).body.at);
        assert!(far < 0.2 * hub.radius, "it is still {far} away");
    }

    #[test]
    fn two_singularities_that_fall_towards_each_other_end_as_one() {
        for (mass, start) in [(3.0, 0.06), (10.0, 0.08), (60.0, 0.12)] {
            let body = |x: f64| Body { at: (x, 0.5), mass };
            let (one, other) = (body(0.8 - start), body(0.8 + start));
            // They do not head straight for each other.
            let aside = Well::of(other, (0.0, 0.0)).orbit(one.at).1.abs() * 0.15;
            let mut pair = [(one, (0.0, aside)), (other, (0.0, -aside))];
            let mut met = None;
            for beat in 0..2000 {
                if spirals(pair[0], pair[1]) {
                    met = Some(beat);
                    break;
                }
                for nth in 0..2 {
                    let ((own, speed), (body, pace)) = (pair[nth], pair[1 - nth]);
                    let path = towards(own.at, speed, &[Well::of(body, pace)]);
                    let path = path.venture(speed, SHORTEST, SHORTEST, SKY);
                    pair[nth] = (Body { at: path.to, ..own }, path.then);
                }
            }
            assert!(met.is_some_and(|beat| beat > 0), "{mass} suns: {met:?}");
        }
        // Two that only pass each other by at high speed do not.
        let light = |x: f64| Body {
            at: (x, 0.5),
            mass: 3.0,
        };
        let slow = (light(0.8), (0.0, 0.0));
        assert!(!spirals(slow, (light(0.81), (0.0, 0.2))));
        assert!(close(spiral(0.0), SPIRAL) && spiral(500.0) > 1.5 * SPIRAL);
    }

    #[test]
    fn dark_matter_brings_the_heaviest_bodies_to_the_middle_of_the_sky() {
        // How far from the middle each still gets after a minute and a half,
        // from the same place and with the same speed.
        let swing = |mass: f64| {
            let way = follow(((0.3, 0.5), (0.0, 0.02)), 180.0, |at, speed, _| {
                let mut pulls = free(at, mass, speed);
                pulls.space(SKY, 0.0);
                pulls
            });
            way.iter()
                .filter(|(now, _)| *now >= 90.0)
                .map(|(_, path)| span(path.at, (SKY.wide / 2.0, SKY.tall / 2.0)))
                .fold(0.0, f64::max)
        };
        let (star, giant) = (swing(1.0), swing(500.0));
        assert!(star > 0.3, "a star slowed down: {star}");
        assert!(giant < 0.5 * star, "{giant} against {star}");
        assert!(dragged((0.4, 0.4), SKY, 200.0) > 10.0 * dragged((0.4, 0.4), SKY, 1.0));
        assert!(dragged((0.4, 0.4), SKY, 0.0) < 1e-12);
    }

    #[test]
    fn dark_matter_holds_the_sky_together_but_gently() {
        let middle = (SKY.wide / 2.0, SKY.tall / 2.0);
        assert!(length(halo(middle, SKY)) < 1e-12);
        assert!(halo((0.1, 0.9), SKY).0 > 0.0 && halo((0.1, 0.9), SKY).1 < 0.0);
        // A small cluster pulls harder on the stars close to it.
        let cluster = Well::of(well(0.35, 0.3, 60.0).body, (0.0, 0.0));
        let cluster = cluster.adds((0.0, 0.0), (0.3, 0.3));
        assert!(length(halo((0.3, 0.3), SKY)) < 0.2 * length(cluster));
        // What flies off from the middle turns round before the edge.
        for way in [(0.02, 0.0), (0.0, -0.02), (0.014, 0.014)] {
            for (_, path) in follow((middle, way), 100.0, |at, speed, _| {
                let mut pulls = free(at, 0.0, speed);
                pulls.space(SKY, 0.0);
                pulls
            }) {
                let (x, y) = path.at;
                let edge = x.min(SKY.wide - x).min(y).min(SKY.tall - y);
                assert!(edge > 0.02, "{way:?} came as close as {edge}");
            }
        }
    }

    #[test]
    fn gas_goes_round_faster_close_to_a_singularity() {
        let hub = Gathering {
            body: Body {
                at: (0.5, 0.5),
                mass: 200.0,
            },
            radius: 0.05,
            turning: 0.2,
            ..Gathering::default()
        };
        let hole = Well::of(well(0.5, 0.5, 100.0).body, (0.0, 0.0));
        let rest = Well {
            body: hole.body,
            ..hub.well()
        };
        let at = (0.52, 0.5);
        let (even, heavy) = (hub.swirl(at, &[hub.well()]), hub.swirl(at, &[hole, rest]));
        assert!(heavy.1 > 1.5 * even.1, "{heavy:?} {even:?}");
        // A star that forms there goes round for good.
        for (_, path) in follow((at, heavy), 20.0, |at, speed, _| {
            towards(at, speed, &[hole, rest])
        }) {
            let far = span(path.at, hub.body.at);
            assert!((0.018..0.022).contains(&far), "{far} away");
        }
    }
}
