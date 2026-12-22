//! Which cells may grow, and what a tissue does when it loses one.

use acton_reactive::prelude::SupervisionStrategy;

/// How many cells each tissue has.
pub const CELLS: usize = 8;

/// The last stage of a cell. It begins at 0.
pub const GROWN: u8 = 4;

/// How far each cell of a tissue has grown. Nobody is there where it is
/// `None`.
pub type Stages = [Option<u8>; CELLS];

/// A kind of tissue.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Kind {
    /// The lining of a gut. Each cell works for itself.
    #[default]
    Lining,
    /// Germ cells of a fruit fly, which are joined and ripen in step.
    Cyst,
    /// The limb of a salamander, which grows outwards from the body.
    Limb,
}

impl Kind {
    /// All of them, in the order of their numbers.
    pub const ALL: [Self; 3] = [Self::Lining, Self::Cyst, Self::Limb];

    /// Its number on the page.
    pub const fn number(self) -> u32 {
        match self {
            Self::Lining => 0,
            Self::Cyst => 1,
            Self::Limb => 2,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Lining => "lining",
            Self::Cyst => "cyst",
            Self::Limb => "limb",
        }
    }

    /// Which cells its supervisor starts again when it loses one.
    pub const fn strategy(self) -> SupervisionStrategy {
        match self {
            Self::Lining => SupervisionStrategy::OneForOne,
            Self::Cyst => SupervisionStrategy::OneForAll,
            Self::Limb => SupervisionStrategy::RestForOne,
        }
    }

    /// Whether this cell has what it needs to grow by one stage.
    pub fn may_grow(self, stages: &Stages, cell: usize) -> bool {
        let Some(stage) = stages.get(cell).copied().flatten() else {
            return false;
        };
        let depends = match self {
            Self::Lining => true,
            // All of them share what is in them, so none gets ahead.
            Self::Cyst => stages
                .iter()
                .all(|other| other.is_some_and(|other| other >= stage)),
            // It grows out of the one before it, once that is finished.
            Self::Limb => cell
                .checked_sub(1)
                .is_none_or(|before| stages[before] == Some(GROWN)),
        };
        stage < GROWN && depends
    }
}

#[cfg(test)]
mod tests {
    use super::{Kind, Stages, CELLS, GROWN};

    const NEW: Stages = [Some(0); CELLS];

    fn growing(kind: Kind, stages: &Stages) -> Vec<usize> {
        (0..CELLS)
            .filter(|cell| kind.may_grow(stages, *cell))
            .collect()
    }

    fn with(mut stages: Stages, cell: usize, stage: Option<u8>) -> Stages {
        stages[cell] = stage;
        stages
    }

    #[test]
    fn cells_of_a_lining_grow_whatever_the_others_do() {
        let stages = with(with(NEW, 2, None), 5, Some(3));
        assert_eq!(growing(Kind::Lining, &stages), [0, 1, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn a_cyst_waits_for_its_last_cell() {
        assert_eq!(growing(Kind::Cyst, &NEW).len(), CELLS);
        // One is ahead and waits for the others.
        let ahead = with(NEW, 3, Some(1));
        assert_eq!(growing(Kind::Cyst, &ahead), [0, 1, 2, 4, 5, 6, 7]);
        // Without one of them none can go on.
        assert_eq!(growing(Kind::Cyst, &with(NEW, 3, None)), []);
    }

    #[test]
    fn a_limb_grows_at_its_end_only() {
        assert_eq!(growing(Kind::Limb, &NEW), [0]);
        let begun = with(with(NEW, 0, Some(GROWN)), 1, Some(GROWN - 1));
        assert_eq!(growing(Kind::Limb, &begun), [1]);
        assert_eq!(growing(Kind::Limb, &with(begun, 1, Some(GROWN))), [2]);
        assert_eq!(growing(Kind::Limb, &with(begun, 1, None)), []);
    }

    #[test]
    fn a_grown_tissue_rests() {
        for kind in Kind::ALL {
            assert_eq!(growing(kind, &[Some(GROWN); CELLS]), []);
            assert!(!kind.may_grow(&NEW, CELLS));
        }
    }

    #[test]
    fn the_page_finds_each_kind_by_its_number() {
        for (nth, kind) in (0..).zip(Kind::ALL) {
            assert_eq!(kind.number(), nth);
        }
    }
}
