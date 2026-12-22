//! How cells are grouped, and which of a group may grow.

use acton_reactive::prelude::{SupervisionStrategy, MAX_SUPERVISION_DEPTH};
use std::fmt;
use std::ops::Range;

/// The last stage of a cell. It begins at 0.
pub const GROWN: u8 = 4;

/// The stage from which others can grow outwards from a cell.
const BEARING: u8 = 1;

/// What a cell of a group needs before it can grow by one stage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Rule {
    /// Nothing. It works for itself.
    #[default]
    Alone,
    /// All the others, none of them behind it.
    InStep,
    /// The one that is this many before it, which must have begun to grow.
    Outwards(usize),
}

/// A supervisor and what it looks after: some cells, and some groups with
/// supervisors of their own.
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub strategy: SupervisionStrategy,
    pub rule: Rule,
    /// Its own cells. No two groups share a number.
    pub cells: Vec<u32>,
    pub parts: Vec<Self>,
    /// How many cells of the group it belongs to come before it. It starts
    /// after those and grows from the last of them.
    pub after: usize,
}

impl Group {
    fn of_cells(
        name: String,
        strategy: SupervisionStrategy,
        rule: Rule,
        cells: impl IntoIterator<Item = u32>,
    ) -> Self {
        Self {
            name,
            strategy,
            rule,
            cells: cells.into_iter().collect(),
            parts: Vec::new(),
            after: 0,
        }
    }

    /// One without cells of its own. Each of its parts gets by without the
    /// others.
    fn of_parts(name: String, after: usize, parts: Vec<Self>) -> Self {
        Self {
            parts,
            after,
            ..Self::of_cells(name, SupervisionStrategy::OneForOne, Rule::Alone, [])
        }
    }

    /// The numbers of its own cells and of all the cells below it, which
    /// have no gaps.
    pub fn span(&self) -> Range<u32> {
        let own = self.cells.iter().map(|&cell| cell..cell + 1);
        let all = own.chain(self.parts.iter().map(Self::span));
        all.filter(|it| !it.is_empty())
            .reduce(|a, b| a.start.min(b.start)..a.end.max(b.end))
            .unwrap_or(0..0)
    }

    /// How many levels of supervised actors there are below this one.
    fn levels(&self) -> usize {
        let parts = self.parts.iter().map(|part| 1 + part.levels());
        parts.max().unwrap_or(0).max(self.cells.len().min(1))
    }

    /// Whether Acton can supervise all of it.
    ///
    /// # Errors
    ///
    /// Fails if groups lie within groups more often than supervision allows.
    pub fn check(&self) -> Result<(), TooDeep> {
        let levels = self.levels();
        if levels > MAX_SUPERVISION_DEPTH {
            return Err(TooDeep { levels });
        }
        Ok(())
    }
}

/// Groups that lie within each other too often to be supervised.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TooDeep {
    pub levels: usize,
}

impl fmt::Display for TooDeep {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { levels } = self;
        write!(
            f,
            "it needs {levels} levels of supervision, and {MAX_SUPERVISION_DEPTH} are possible"
        )
    }
}

impl std::error::Error for TooDeep {}

/// How many cells there are of each sort.
#[derive(Clone, Debug)]
pub struct Sizes {
    /// The cells around each villus of a gut.
    pub villi: Vec<u32>,
    /// The germ cells in each cyst of a testis.
    pub cysts: Vec<u32>,
    /// The cells of an arm without its fingers.
    pub arm: u32,
    pub fingers: Vec<u32>,
    /// How many cells of the arm lie side by side, and of a finger.
    pub row: u32,
    pub finger_row: u32,
}

/// Three tissues on one slide: a gut, a testis and an arm. Their cells are
/// numbered in this order, and those of the arm from the body outwards.
pub fn slide(sizes: &Sizes) -> Group {
    let mut next = 0;
    let mut take = |count: u32| {
        let first = next;
        next += count;
        first..next
    };
    let row = |cells: u32| Rule::Outwards(usize::try_from(cells.max(1)).unwrap_or(1));
    let mut several = |name: &str, counts: &[u32], strategy, rule| -> Vec<Group> {
        (0..)
            .zip(counts)
            .map(|(nth, count): (u32, _)| {
                Group::of_cells(format!("{name}-{nth}"), strategy, rule, take(*count))
            })
            .collect()
    };
    let villi = several(
        "villus",
        &sizes.villi,
        SupervisionStrategy::OneForOne,
        Rule::Alone,
    );
    let cysts = several(
        "cyst",
        &sizes.cysts,
        SupervisionStrategy::OneForAll,
        Rule::InStep,
    );
    let outwards = SupervisionStrategy::RestForOne;
    let mut arm = several("arm", &[sizes.arm], outwards, row(sizes.row));
    let fingers = several("finger", &sizes.fingers, outwards, row(sizes.finger_row));

    // The hand comes after all cells of the arm, so any cut takes it too.
    if let Some(arm) = arm.first_mut() {
        let hand = Group::of_parts("hand".into(), arm.cells.len(), fingers);
        arm.parts.push(hand);
    }
    let mut tissues = vec![
        Group::of_parts("gut".into(), 0, villi),
        Group::of_parts("testis".into(), 0, cysts),
    ];
    tissues.append(&mut arm);
    Group::of_parts("slide".into(), 0, tissues)
}

/// A stretch of nerve fibre from one fork to the next, or to a tip.
#[derive(Clone, Copy, Debug)]
pub struct Stretch {
    /// How many segments it has.
    pub segments: u32,
    /// How many stretches go on from its end.
    pub branches: u32,
}

/// Nerve cells side by side, each with one branching fibre.
///
/// Every stretch comes before those that go on from it, and a branch comes
/// with all of its own branches before the next one does. The segments are
/// numbered in the same order, each stretch from the cell body outwards.
pub fn nerve(stretches: &[Stretch]) -> Group {
    let mut left = stretches.iter().copied();
    let mut next = 0;
    let mut fibres = Vec::new();
    while let Some(first) = left.next() {
        let fibre = Path::from(first, &mut left, &mut next);
        fibres.push(fibre.group(format!("fibre-{}", fibres.len())));
    }
    Group::of_parts("nerve".into(), 0, fibres)
}

/// A fibre followed from its beginning to one of its tips.
///
/// At each fork one branch carries it on, and the others are its side
/// branches. So a fork only takes more supervisors for what turns off
/// there, and a fibre can fork far more often than supervisors can nest.
struct Path {
    segments: Vec<u32>,
    /// The side branches, with how many of the segments come before them.
    sides: Vec<(usize, Vec<Self>)>,
    /// How often side branches have side branches of their own.
    nested: usize,
}

impl Path {
    /// The path that begins with this stretch. All that goes on from it is
    /// taken from `left`.
    fn from(of: Stretch, left: &mut impl Iterator<Item = Stretch>, next: &mut u32) -> Self {
        let first = *next;
        *next += of.segments;
        let mut segments: Vec<u32> = (first..*next).collect();
        let mut branches = Vec::new();
        for _ in 0..of.branches {
            let Some(branch) = left.next() else { break };
            branches.push(Self::from(branch, left, next));
        }
        // The one that nests most goes on, which keeps the rest shallow.
        let most = (0..branches.len())
            .max_by_key(|&nth| (branches[nth].nested, branches[nth].segments.len()));
        let Some(most) = most else {
            return Self {
                segments,
                sides: Vec::new(),
                nested: 0,
            };
        };
        let main = branches.remove(most);
        let fork = segments.len();
        segments.extend(main.segments);
        let deepest = branches.iter().map(|side| 1 + side.nested).max();
        let mut sides = Vec::new();
        if !branches.is_empty() {
            sides.push((fork, branches));
        }
        sides.extend(main.sides.into_iter().map(|(at, side)| (fork + at, side)));
        Self {
            segments,
            sides,
            nested: main.nested.max(deepest.unwrap_or(0)),
        }
    }

    /// Its supervisors. A cut takes all that starts later, which is the rest
    /// of the path and what turns off from there. Side branches get by
    /// without each other.
    fn group(self, name: String) -> Group {
        let forks = self.sides.into_iter().map(|(at, sides)| {
            let sides = (0..).zip(sides);
            let sides = sides.map(|(nth, side): (u32, _)| side.group(format!("branch-{nth}")));
            Group::of_parts(format!("fork-{at}"), at, sides.collect())
        });
        Group {
            parts: forks.collect(),
            ..Group::of_cells(
                name,
                SupervisionStrategy::RestForOne,
                Rule::Outwards(1),
                self.segments,
            )
        }
    }
}

/// How far the cells of one group have grown.
#[derive(Clone, Debug, Default)]
pub struct Growth {
    rule: Rule,
    /// Nobody is there where it is `None`.
    stages: Vec<Option<u8>>,
    /// Those that have been told to go on.
    growing: Vec<bool>,
    /// Whether what the whole group grows from is finished.
    open: bool,
}

impl Growth {
    pub fn new(rule: Rule, cells: usize) -> Self {
        Self {
            rule,
            stages: vec![None; cells],
            growing: vec![false; cells],
            open: false,
        }
    }

    /// Lets the group begin. Tells which cells grow because of that.
    pub fn begin(&mut self) -> Vec<usize> {
        self.open = true;
        self.go(0..self.stages.len())
    }

    /// Notes that a cell reached this stage, which is 0 for a new one. Tells
    /// which cells grow because of that.
    pub fn reached(&mut self, cell: usize, stage: u8) -> Vec<usize> {
        self.note(cell, Some(stage));
        match self.rule {
            Rule::Alone => self.go(cell..cell + 1),
            Rule::InStep => self.go(0..self.stages.len()),
            Rule::Outwards(row) => {
                let mut next = self.go(cell..cell + 1);
                next.extend(self.go(cell + row..cell + row + 1));
                next
            }
        }
    }

    /// Notes that nobody is there any more.
    pub fn lost(&mut self, cell: usize) {
        self.note(cell, None);
    }

    /// How many of its first cells others can grow from, once it has begun.
    pub fn reach(&self) -> Option<usize> {
        let bears = |stage: &&Option<u8>| **stage >= Some(BEARING);
        self.open
            .then(|| self.stages.iter().take_while(bears).count())
    }

    fn note(&mut self, cell: usize, stage: Option<u8>) {
        if let (Some(old), Some(growing)) = (self.stages.get_mut(cell), self.growing.get_mut(cell))
        {
            *old = stage;
            *growing = false;
        }
    }

    /// Those of these cells that can grow and have not been told yet.
    fn go(&mut self, cells: Range<usize>) -> Vec<usize> {
        let next: Vec<usize> = cells.filter(|cell| self.may_grow(*cell)).collect();
        for cell in &next {
            self.growing[*cell] = true;
        }
        next
    }

    fn may_grow(&self, cell: usize) -> bool {
        let Some(stage) = self.stages.get(cell).copied().flatten() else {
            return false;
        };
        let depends = match self.rule {
            Rule::Alone => true,
            // They share what is in them, so none gets ahead.
            Rule::InStep => self
                .stages
                .iter()
                .all(|other| other.is_some_and(|other| other >= stage)),
            Rule::Outwards(row) => cell
                .checked_sub(row)
                .is_none_or(|before| self.stages[before] >= Some(BEARING)),
        };
        self.open && stage < GROWN && !self.growing[cell] && depends
    }
}

#[cfg(test)]
mod tests {
    use super::{nerve, slide, Growth, Rule, Sizes, Stretch, TooDeep, GROWN};
    use acton_reactive::prelude::{SupervisionStrategy, MAX_SUPERVISION_DEPTH};

    fn alive(rule: Rule, cells: usize) -> Growth {
        let mut growth = Growth::new(rule, cells);
        for cell in 0..cells {
            assert_eq!(growth.reached(cell, 0), [], "it has not begun");
        }
        growth
    }

    #[test]
    fn cells_of_a_lining_grow_whatever_the_others_do() {
        let mut growth = alive(Rule::Alone, 4);
        assert_eq!(growth.begin(), [0, 1, 2, 3]);
        growth.lost(2);
        assert_eq!(growth.reached(1, 1), [1]);
        assert_eq!(growth.reached(2, 0), [2]);
        assert_eq!(growth.reached(1, GROWN), []);
    }

    #[test]
    fn a_cyst_waits_for_its_last_cell() {
        let mut growth = alive(Rule::InStep, 3);
        assert_eq!(growth.begin(), [0, 1, 2]);
        assert_eq!(growth.reached(0, 1), []);
        assert_eq!(growth.reached(2, 1), []);
        assert_eq!(growth.reached(1, 1), [0, 1, 2]);
        // Without one of them none can go on.
        growth.lost(1);
        assert_eq!(growth.reached(0, 2), []);
    }

    #[test]
    fn an_arm_grows_from_the_body_outwards() {
        let mut growth = alive(Rule::Outwards(2), 5);
        assert_eq!(growth.begin(), [0, 1]);
        assert_eq!(growth.reached(0, 1), [0, 2]);
        assert_eq!(growth.reached(1, GROWN), [3]);
        assert_eq!(growth.reached(3, GROWN), []);
        assert_eq!(growth.reached(2, 1), [2, 4]);
        assert_eq!(growth.reach(), Some(4));
        growth.reached(4, 1);
        assert_eq!(growth.reach(), Some(5));
        growth.lost(2);
        assert_eq!(growth.reach(), Some(2));
        assert_eq!(alive(Rule::Outwards(1), 3).reach(), None);
    }

    const fn stretch(segments: u32, branches: u32) -> Stretch {
        Stretch { segments, branches }
    }

    #[test]
    fn a_fibre_goes_on_through_its_forks() {
        let nerve = nerve(&[
            stretch(5, 2),
            stretch(3, 2),
            stretch(2, 0),
            stretch(4, 0),
            stretch(6, 0),
            stretch(7, 0),
        ]);
        assert_eq!(nerve.strategy, SupervisionStrategy::OneForOne);
        let [branched, plain] = nerve.parts.as_slice() else {
            panic!("there are two fibres");
        };
        assert_eq!((branched.span(), plain.span()), (0..20, 20..27));
        assert_eq!(branched.strategy, SupervisionStrategy::RestForOne);
        // It goes on where there are more forks, and then where it is longer.
        let path: Vec<u32> = (0..8).chain(10..14).collect();
        assert_eq!(branched.cells, path);
        let [first, second] = branched.parts.as_slice() else {
            panic!("it forks twice");
        };
        assert_eq!((first.after, first.span()), (5, 14..20));
        assert_eq!((second.after, second.span()), (8, 8..10));
        assert_eq!(first.strategy, SupervisionStrategy::OneForOne);
        assert_eq!(first.parts[0].strategy, SupervisionStrategy::RestForOne);
        assert_ne!(first.name, second.name);
    }

    /// Stretches that all fork until there are this many forks on every way.
    fn bushy(forks: u32) -> Vec<Stretch> {
        if forks == 0 {
            return vec![stretch(1, 0)];
        }
        let branch = bushy(forks - 1);
        [vec![stretch(1, 2)], branch.clone(), branch].concat()
    }

    #[test]
    fn a_fibre_may_fork_often_but_not_nest_too_deep() {
        // Each side branch of a side branch takes two more levels.
        assert_eq!(nerve(&bushy(4)).check(), Ok(()));
        let levels = MAX_SUPERVISION_DEPTH + 2;
        assert_eq!(nerve(&bushy(5)).check(), Err(TooDeep { levels }));
        let mut long = [stretch(2, 2), stretch(1, 0)].repeat(40);
        long.push(stretch(2, 0));
        assert_eq!(nerve(&long).check(), Ok(()));
    }

    #[test]
    fn every_cell_has_one_supervisor() {
        let sizes = Sizes {
            villi: vec![3, 4],
            cysts: vec![2, 2],
            arm: 6,
            fingers: vec![2, 3],
            row: 2,
            finger_row: 1,
        };
        let slide = slide(&sizes);
        assert_eq!(slide.span(), 0..22);
        let [gut, testis, arm] = slide.parts.as_slice() else {
            panic!("there are three tissues");
        };
        assert_eq!((gut.span(), testis.span()), (0..7, 7..11));
        assert_eq!(arm.cells, (11..17).collect::<Vec<_>>());
        assert_eq!((arm.span(), arm.parts[0].after), (11..22, 6));
        let fingers = &arm.parts[0].parts;
        assert_eq!((fingers[0].span(), fingers[1].span()), (17..19, 19..22));
        assert_eq!(gut.parts[1].strategy, SupervisionStrategy::OneForOne);
        assert_eq!(testis.parts[1].strategy, SupervisionStrategy::OneForAll);
        assert_eq!(arm.strategy, SupervisionStrategy::RestForOne);
        assert_eq!(fingers[1].strategy, SupervisionStrategy::RestForOne);
        assert_eq!(arm.parts[0].strategy, SupervisionStrategy::OneForOne);
    }
}
