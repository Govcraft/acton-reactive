//! Where each firefly sits and which supervisor owns it. Nothing here
//! touches an actor, so the geometry is tested on any target.

/// How a colony's supervisor reacts when one of its fireflies dies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Care {
    /// Restart only the firefly that died.
    OneForOne,
    /// Restart the whole colony.
    OneForAll,
    /// Restart the firefly that died and every one started after it.
    RestForOne,
}

/// A grid of fireflies split into square colonies, in three vertical bands
/// that each use a different supervision strategy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meadow {
    /// Fireflies in each row.
    pub cols: u32,
    /// Rows of fireflies.
    pub rows: u32,
    /// Fireflies along one side of a colony.
    pub side: u32,
}

impl Meadow {
    /// Lays out a meadow. A zero dimension is raised to one.
    pub fn new(cols: u32, rows: u32, side: u32) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
            side: side.max(1),
        }
    }

    /// The number of fireflies.
    pub const fn cells(&self) -> u32 {
        self.cols * self.rows
    }

    const fn colony_cols(&self) -> u32 {
        self.cols.div_ceil(self.side)
    }

    const fn colony_rows(&self) -> u32 {
        self.rows.div_ceil(self.side)
    }

    /// The number of colonies.
    pub const fn colonies(&self) -> u32 {
        self.colony_cols() * self.colony_rows()
    }

    /// The colony that supervises a cell.
    pub const fn colony_of(&self, cell: u32) -> u32 {
        let (col, row) = (cell % self.cols, cell / self.cols);
        (row / self.side) * self.colony_cols() + col / self.side
    }

    /// The cells of a colony in the order their actors start: row by row.
    pub fn members(&self, colony: u32) -> Vec<u32> {
        let left = (colony % self.colony_cols()) * self.side;
        let top = (colony / self.colony_cols()) * self.side;
        let mut cells = Vec::new();
        for row in top..(top + self.side).min(self.rows) {
            for col in left..(left + self.side).min(self.cols) {
                cells.push(row * self.cols + col);
            }
        }
        cells
    }

    /// The strategy of a colony. The meadow is cut into three bands of
    /// whole colonies from left to right.
    pub const fn care_of(&self, colony: u32) -> Care {
        let column = colony % self.colony_cols();
        match column * 3 / self.colony_cols() {
            0 => Care::OneForOne,
            1 => Care::OneForAll,
            _ => Care::RestForOne,
        }
    }

    /// The first cell column of the second and third bands.
    pub const fn band_edges(&self) -> [u32; 2] {
        let wide = self.colony_cols();
        let (second, third) = (wide.div_ceil(3), (wide * 2).div_ceil(3));
        [second * self.side, third * self.side]
    }

    /// The cells that touch a cell, including diagonals.
    pub fn neighbours(&self, cell: u32) -> Vec<u32> {
        let (col, row) = (cell % self.cols, cell / self.cols);
        let mut near = Vec::with_capacity(8);
        for y in row.saturating_sub(1)..=(row + 1).min(self.rows - 1) {
            for x in col.saturating_sub(1)..=(col + 1).min(self.cols - 1) {
                if (x, y) != (col, row) {
                    near.push(y * self.cols + x);
                }
            }
        }
        near
    }

    /// Whether two cells touch only at a corner.
    pub const fn diagonal(&self, a: u32, b: u32) -> bool {
        a % self.cols != b % self.cols && a / self.cols != b / self.cols
    }

    /// The cells no further than `radius` cells from the cell at `col`,
    /// `row`. The centre may lie outside the meadow.
    pub fn within(&self, col: u32, row: u32, radius: u32) -> Vec<u32> {
        let mut cells = Vec::new();
        let rows = row.saturating_sub(radius)..=row.saturating_add(radius).min(self.rows - 1);
        for y in rows {
            let cols = col.saturating_sub(radius)..=col.saturating_add(radius).min(self.cols - 1);
            for x in cols {
                let (dx, dy) = (u64::from(x.abs_diff(col)), u64::from(y.abs_diff(row)));
                if dx * dx + dy * dy <= u64::from(radius) * u64::from(radius) {
                    cells.push(y * self.cols + x);
                }
            }
        }
        cells
    }
}

#[cfg(test)]
mod tests {
    use super::{Care, Meadow};

    #[test]
    fn every_cell_belongs_to_exactly_one_colony_in_start_order() {
        let meadow = Meadow::new(10, 7, 4);
        assert_eq!(meadow.colonies(), 3 * 2);
        let mut seen = vec![0_u32; meadow.cells() as usize];
        for colony in 0..meadow.colonies() {
            let members = meadow.members(colony);
            assert!(members.windows(2).all(|pair| pair[0] < pair[1]));
            for cell in members {
                assert_eq!(meadow.colony_of(cell), colony);
                seen[cell as usize] += 1;
            }
        }
        assert!(seen.iter().all(|&count| count == 1));
        // The ragged right and bottom edges hold partial colonies.
        assert_eq!(meadow.members(2), [8, 9, 18, 19, 28, 29, 38, 39]);
        assert_eq!(meadow.members(5).len(), 2 * 3);
    }

    #[test]
    fn the_three_bands_cover_whole_colonies_from_left_to_right() {
        let meadow = Meadow::new(36, 4, 4);
        let cares: Vec<Care> = (0..9).map(|colony| meadow.care_of(colony)).collect();
        assert_eq!(cares[..3], [Care::OneForOne; 3]);
        assert_eq!(cares[3..6], [Care::OneForAll; 3]);
        assert_eq!(cares[6..], [Care::RestForOne; 3]);
        assert_eq!(meadow.band_edges(), [12, 24]);
        // A band edge always falls between two colonies.
        let uneven = Meadow::new(40, 4, 4);
        for edge in uneven.band_edges() {
            assert_eq!(edge % 4, 0);
            let (before, after) = (uneven.colony_of(edge - 1), uneven.colony_of(edge));
            assert_ne!(uneven.care_of(before), uneven.care_of(after));
        }
    }

    #[test]
    fn neighbours_stop_at_the_edges_and_never_include_the_cell() {
        let meadow = Meadow::new(4, 3, 2);
        assert_eq!(meadow.neighbours(0), [1, 4, 5]);
        assert_eq!(meadow.neighbours(5), [0, 1, 2, 4, 6, 8, 9, 10]);
        assert_eq!(meadow.neighbours(11), [6, 7, 10]);
        for cell in 0..meadow.cells() {
            assert!(!meadow.neighbours(cell).contains(&cell));
        }
    }

    #[test]
    fn a_swat_takes_the_cells_within_its_radius() {
        let meadow = Meadow::new(6, 6, 3);
        assert_eq!(meadow.within(2, 2, 0), [14]);
        assert_eq!(meadow.within(2, 2, 1), [8, 13, 14, 15, 20]);
        assert_eq!(meadow.within(0, 0, 1), [0, 1, 6]);
        assert_eq!(meadow.within(5, 5, 1), [29, 34, 35]);
        assert_eq!(meadow.within(40, 2, 1), [0_u32; 0]);
        assert_eq!(meadow.within(2, 40, 1), [0_u32; 0]);
        assert_eq!(meadow.within(3, 3, u32::MAX).len(), 36);
    }

    #[test]
    fn only_cells_that_differ_in_both_directions_are_diagonal() {
        let meadow = Meadow::new(4, 3, 2);
        assert!(meadow.diagonal(5, 0));
        assert!(meadow.diagonal(5, 10));
        assert!(!meadow.diagonal(5, 4));
        assert!(!meadow.diagonal(5, 9));
    }
}
