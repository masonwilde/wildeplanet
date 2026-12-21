//! The four sides of a grid's cell, each between two corners, for lines drawn along cells'
//! sides: a lake's outline, a cliff.
//!
//! The sides go round the cell counter-clockwise seen from outside the planet, a face's
//! columns crossed with its rows being its normal. So walked from its first end to its second
//! a side has its own cell on its left and the cell across it on its right.

use crate::cube::{CubeGrid, Face};

/// One side of a cell.
pub(super) struct CellSide {
    /// The side's two ends, each said by the cells that meet there, which every cell at the
    /// corner says alike.
    pub(super) ends: [Vec<usize>; 2],
    /// The cell across the side.
    pub(super) neighbour: usize,
}

impl CellSide {
    pub(super) fn is_side_between(&self, ends: &[Vec<usize>; 2]) -> bool {
        self.ends.iter().all(|end| ends.contains(end))
    }
}

/// A cell's four sides. Each is the two corners it runs between, as steps down the rows and
/// along the columns from the cell's least corner, and the step to the cell across it.
pub(super) const CELL_SIDES: [([(u32, u32); 2], (i64, i64)); 4] = [
    ([(0, 0), (0, 1)], (-1, 0)),
    ([(0, 1), (1, 1)], (0, 1)),
    ([(1, 1), (1, 0)], (1, 0)),
    ([(1, 0), (0, 0)], (0, -1)),
];

/// The cell across one of a cell's sides, by the side's place in [`CELL_SIDES`].
pub(super) fn cell_across(
    grid: CubeGrid,
    (face, row, column): (Face, u32, u32),
    side: usize,
) -> usize {
    let (_, (row_step, column_step)) = CELL_SIDES[side];
    let (face, row, column) = grid.wrapped_sample(
        face,
        i64::from(row) + row_step,
        i64::from(column) + column_step,
    );
    grid.sample_index(face, row, column)
}

pub(super) fn cell_sides(grid: CubeGrid, (face, row, column): (Face, u32, u32)) -> [CellSide; 4] {
    let mut side = 0..CELL_SIDES.len();
    CELL_SIDES.map(|(corners, _)| {
        let side = side.next().expect("one number a side");
        let corners = corners.map(|(down, along)| (row + down, column + along));
        CellSide {
            ends: corners.map(|(row, column)| grid.samples_meeting_at_corner(face, row, column)),
            neighbour: cell_across(grid, (face, row, column), side),
        }
    })
}
