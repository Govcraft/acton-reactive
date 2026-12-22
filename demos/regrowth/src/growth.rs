//! How cells are grouped, and which of a group may grow.

use acton_reactive::prelude::SupervisionStrategy;
use std::ops::Range;

/// The last stage of a cell. It begins at 0.
pub const GROWN: u8 = 4;

/// What a cell of a group needs before it can grow by one stage.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Rule {
    /// Nothing. It works for itself.
    #[default]
    Alone,
    /// All the others, none of them behind it.
    InStep,
    /// The one that is this many before it, which must be finished.
    Outwards(usize),
}

/// A supervisor and what it looks after: some cells, and after those some
/// groups with supervisors of their own.
#[derive(Clone, Debug)]
pub struct Group {
    pub name: String,
    pub strategy: SupervisionStrategy,
    pub rule: Rule,
    /// Its own cells. No two groups share a number.
    pub cells: Range<u32>,
    pub parts: Vec<Self>,
}

impl Group {
    const fn of_cells(
        name: String,
        strategy: SupervisionStrategy,
        rule: Rule,
        cells: Range<u32>,
    ) -> Self {
        Self {
            name,
            strategy,
            rule,
            cells,
            parts: Vec::new(),
        }
    }

    /// One without cells of its own. Each of its parts gets by without the
    /// others.
    fn of_parts(name: &str, first: u32, parts: Vec<Self>) -> Self {
        Self {
            name: name.to_owned(),
            strategy: SupervisionStrategy::OneForOne,
            rule: Rule::Alone,
            cells: first..first,
            parts,
        }
    }

    /// The numbers of its own cells and of all the cells below it.
    pub fn span(&self) -> Range<u32> {
        let end = self.parts.last().map_or(self.cells.end, |it| it.span().end);
        self.cells.start..end
    }
}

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

    let first = |groups: &[Group]| groups.first().map_or(0, |it| it.cells.start);
    // The hand comes after all cells of the arm, so any cut takes it too.
    let hand = Group::of_parts("hand", first(&fingers), fingers);
    if let Some(arm) = arm.first_mut() {
        arm.parts.push(hand);
    }
    let mut tissues = vec![
        Group::of_parts("gut", first(&villi), villi),
        Group::of_parts("testis", first(&cysts), cysts),
    ];
    tissues.append(&mut arm);
    Group::of_parts("slide", 0, tissues)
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

    /// Whether it has begun and all its cells are grown, so that others can
    /// grow from it.
    pub fn finished(&self) -> bool {
        self.open && self.stages.iter().all(|stage| *stage == Some(GROWN))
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
                .is_none_or(|before| self.stages[before] == Some(GROWN)),
        };
        self.open && stage < GROWN && !self.growing[cell] && depends
    }
}

#[cfg(test)]
mod tests {
    use super::{slide, Growth, Rule, Sizes, GROWN};
    use acton_reactive::prelude::SupervisionStrategy;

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
        assert_eq!(growth.reached(0, 1), [0]);
        assert_eq!(growth.reached(0, GROWN), [2]);
        assert_eq!(growth.reached(1, GROWN), [3]);
        assert_eq!(growth.reached(3, GROWN), []);
        assert_eq!(growth.reached(2, GROWN), [4]);
        assert!(!growth.finished());
        growth.reached(4, GROWN);
        assert!(growth.finished());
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
        assert_eq!((arm.cells.clone(), arm.span()), (11..17, 11..22));
        let fingers = &arm.parts[0].parts;
        assert_eq!(
            (fingers[0].cells.clone(), fingers[1].cells.clone()),
            (17..19, 19..22)
        );
        assert_eq!(gut.parts[1].strategy, SupervisionStrategy::OneForOne);
        assert_eq!(testis.parts[1].strategy, SupervisionStrategy::OneForAll);
        assert_eq!(arm.strategy, SupervisionStrategy::RestForOne);
        assert_eq!(fingers[1].strategy, SupervisionStrategy::RestForOne);
        assert_eq!(arm.parts[0].strategy, SupervisionStrategy::OneForOne);
    }
}
