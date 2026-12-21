//! The test planet's landforms: its cliffs ([`super::cliffs`]), ridges and valley floors
//! ([`super::ridges`]), found on one grid of the ground's own heights, no finer than
//! [`LANDFORM_CELLS_PER_SIDE`].

use glam::DVec3;

use super::cliffs::cliff_lines;
use super::ridges::{ridge_lines, valley_floor_lines};
use super::solid_elevation_m;
use crate::cube::{CubeGrid, Face};
use crate::deflate::{map_in_parallel, thread_count};
use crate::landforms::{CLIFF, Landforms, RIDGE, VALLEY_FLOOR};

/// The widest grid landforms are looked for on, in cells a face side: cells 256 m wide on a
/// planet of the default radius (worked out: a face 524,288 m across over 2,048).
const LANDFORM_CELLS_PER_SIDE: u32 = 2_048;

/// The section's list of kinds, each at the number below.
const KINDS: [&str; 3] = [CLIFF, RIDGE, VALLEY_FLOOR];
pub(super) const CLIFF_KIND: u8 = 0;
pub(super) const RIDGE_KIND: u8 = 1;
pub(super) const VALLEY_FLOOR_KIND: u8 = 2;

/// The test planet's landforms for a ground on this grid.
pub fn landforms(seed: u32, radius_m: u32, ground_grid: CubeGrid) -> Landforms {
    let grid = CubeGrid::new(ground_grid.cells_per_side().min(LANDFORM_CELLS_PER_SIDE));
    let heights_m: Vec<i16> = map_in_parallel(
        &face_rows(grid),
        thread_count(),
        || (),
        |_, &(face, row)| {
            (0..grid.cells_per_side())
                .map(|column| {
                    let direction = grid.sample_direction(face, row, column);
                    solid_elevation_m(direction, seed, ground_grid)
                })
                .collect::<Vec<i16>>()
        },
    )
    .concat();
    let kinds = KINDS.map(str::to_owned).to_vec();
    let radius_m = f64::from(radius_m);
    let mut lines = cliff_lines(grid, &heights_m, radius_m);
    lines.extend(ridge_lines(grid, &heights_m, radius_m));
    lines.extend(valley_floor_lines(grid, &heights_m, radius_m));
    Landforms { kinds, lines }
}

/// Every row of every face, in grid order.
pub(super) fn face_rows(grid: CubeGrid) -> Vec<(Face, u32)> {
    Face::ALL
        .into_iter()
        .flat_map(|face| (0..grid.cells_per_side()).map(move |row| (face, row)))
        .collect()
}

/// The direction to a cell's middle.
pub(super) fn middle(grid: CubeGrid, cell: usize) -> DVec3 {
    let (face, row, column) = grid.sample_at(cell);
    grid.sample_direction(face, row, column)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_kind_number_names_its_kind() {
        let landforms = Landforms {
            kinds: KINDS.map(str::to_owned).to_vec(),
            lines: Vec::new(),
        };
        assert_eq!(landforms.kind_number(CLIFF), Some(CLIFF_KIND));
        assert_eq!(landforms.kind_number(RIDGE), Some(RIDGE_KIND));
        assert_eq!(landforms.kind_number(VALLEY_FLOOR), Some(VALLEY_FLOOR_KIND));
    }
}
