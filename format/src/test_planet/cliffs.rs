//! The test planet's cliffs: where its ground between two cells beside each other drops more
//! steeply than a cliff's slope, the side between them is a piece of cliff, and pieces that
//! meet end to end are one cliff line. The ground is taken on a grid of its own, no finer than
//! [`CLIFF_CELLS_PER_SIDE`], at the ground's own heights.
//!
//! A cliff's points are the middles of the sides it runs along, its top the higher cell's
//! height and its foot the lower's. A side is walked with its higher cell on the left
//! ([`super::cell_sides`]), so the foot is on the line's right, as the file has it.

use std::collections::HashMap;

use glam::DVec3;

use super::cell_sides::{CELL_SIDES, cell_across, cell_sides};
use super::solid_elevation_m;
use crate::cube::{CubeGrid, Face};
use crate::deflate::{map_in_parallel, thread_count};
use crate::landforms::{CLIFF, LandformLine, LandformPoint, Landforms};

/// The widest grid cliffs are looked for on, in cells a face side: cells 256 m wide on a planet
/// of the default radius (worked out: a face 524,288 m across over 2,048).
const CLIFF_CELLS_PER_SIDE: u32 = 2_048;

/// The slope between two cells beside each other past which the side between them is a cliff,
/// in degrees. Measured with `relief_summary --across-cells 8` on the default planet
/// (2026-12-21): 1 % of the ground over 2,000 m is steeper than 28 to 31° over 256 m, and
/// 0.1 % of the ground under 1,000 m steeper than 12°.
const CLIFF_SLOPE_DEG: f64 = 30.0;

/// The fewest sides a cliff line runs along. A steep stretch shorter than this is left a slope.
/// A guess.
const MIN_CLIFF_SIDES: usize = 4;

/// What the test planet's cliffs stand at: the kind they are of, and it alone.
const CLIFF_KIND: u8 = 0;

/// A side of a cell that is a piece of cliff: the higher cell and the side's place in
/// [`CELL_SIDES`]. The cell across it is the foot's.
#[derive(Clone, Copy)]
struct CliffSide {
    cell: usize,
    side: usize,
}

/// The test planet's landforms for a ground on this grid: its cliffs.
pub fn landforms(seed: u32, radius_m: u32, ground_grid: CubeGrid) -> Landforms {
    let grid = CubeGrid::new(ground_grid.cells_per_side().min(CLIFF_CELLS_PER_SIDE));
    let rows = face_rows(grid);
    let heights_m: Vec<i16> = map_in_parallel(
        &rows,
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
    Landforms {
        kinds: vec![CLIFF.to_owned()],
        lines: cliff_lines(grid, &heights_m, f64::from(radius_m)),
    }
}

/// Every row of every face, in grid order.
fn face_rows(grid: CubeGrid) -> Vec<(Face, u32)> {
    Face::ALL
        .into_iter()
        .flat_map(|face| (0..grid.cells_per_side()).map(move |row| (face, row)))
        .collect()
}

/// The cliff lines of ground standing at these heights on a grid, one a cell in grid order, on
/// a planet of this radius.
fn cliff_lines(grid: CubeGrid, heights_m: &[i16], radius_m: f64) -> Vec<LandformLine> {
    let least_rise = CLIFF_SLOPE_DEG.to_radians().tan();
    let rows = face_rows(grid);
    let side_count = grid.cells_per_side();
    let pieces: Vec<CliffSide> = map_in_parallel(
        &rows,
        thread_count(),
        || (),
        |_, &(face, row)| {
            let mut pieces = Vec::new();
            for column in 0..side_count {
                let cell = grid.sample_index(face, row, column);
                for side in 0..CELL_SIDES.len() {
                    let foot = cell_across(grid, (face, row, column), side);
                    let drop_m = f64::from(heights_m[cell]) - f64::from(heights_m[foot]);
                    if drop_m <= 0.0 {
                        continue;
                    }
                    let apart_m = middle(grid, cell).angle_between(middle(grid, foot)) * radius_m;
                    if drop_m > least_rise * apart_m {
                        pieces.push(CliffSide { cell, side });
                    }
                }
            }
            pieces
        },
    )
    .concat();
    joined_end_to_end(grid, &pieces)
        .into_iter()
        .filter(|(line, _)| line.len() >= MIN_CLIFF_SIDES)
        .map(|(line, is_closed)| LandformLine {
            kind: CLIFF_KIND,
            is_closed,
            points: line
                .iter()
                .map(|&piece| cliff_point(grid, heights_m, pieces[piece]))
                .collect(),
        })
        .collect()
}

/// The direction to a cell's middle.
fn middle(grid: CubeGrid, cell: usize) -> DVec3 {
    let (face, row, column) = grid.sample_at(cell);
    grid.sample_direction(face, row, column)
}

/// The point a piece of cliff stands for: the middle of its side, between its two cells.
fn cliff_point(grid: CubeGrid, heights_m: &[i16], piece: CliffSide) -> LandformPoint {
    let foot = cell_across(grid, grid.sample_at(piece.cell), piece.side);
    let place = (middle(grid, piece.cell) + middle(grid, foot)).normalize();
    LandformPoint {
        direction: place.as_vec3().to_array(),
        top_elevation_m: f32::from(heights_m[piece.cell]),
        foot_elevation_m: f32::from(heights_m[foot]),
    }
}

/// A corner, and after it the other corners of every cell that meets there, each once: where a
/// cliff stepping across the grid goes on from.
fn corner_and_those_near(grid: CubeGrid, corner: &[usize]) -> Vec<Vec<usize>> {
    let mut near = vec![corner.to_vec()];
    for &cell in corner {
        for side in cell_sides(grid, grid.sample_at(cell)) {
            for end in side.ends {
                if !near.contains(&end) {
                    near.push(end);
                }
            }
        }
    }
    near
}

/// The pieces joined into lines, each the pieces' places in order and whether it closes on
/// itself. A line goes on to a piece beginning where it ends, or failing one, to a piece
/// beginning at another corner of a cell at its end: a cliff running slantwise to the grid
/// steps across it, and its sides meet only across a cell. Where two pieces go on from one
/// place, one is taken and the other begins a line of its own.
fn joined_end_to_end(grid: CubeGrid, pieces: &[CliffSide]) -> Vec<(Vec<usize>, bool)> {
    let ends: Vec<[Vec<usize>; 2]> = pieces
        .iter()
        .map(|piece| {
            let sides = cell_sides(grid, grid.sample_at(piece.cell));
            sides[piece.side].ends.clone()
        })
        .collect();
    let mut beginning_at: HashMap<&[usize], Vec<usize>> = HashMap::new();
    let mut ending_at: HashMap<&[usize], Vec<usize>> = HashMap::new();
    for (piece, [first, last]) in ends.iter().enumerate() {
        beginning_at.entry(first).or_default().push(piece);
        ending_at.entry(last).or_default().push(piece);
    }
    let untaken_at = |at: &HashMap<&[usize], Vec<usize>>, corner: &[usize], is_taken: &[bool]| {
        corner_and_those_near(grid, corner)
            .iter()
            .find_map(|corner| {
                let pieces = at.get(corner.as_slice())?;
                pieces.iter().copied().find(|&piece| !is_taken[piece])
            })
    };
    let mut is_taken = vec![false; pieces.len()];
    let mut lines = Vec::new();
    for first in 0..pieces.len() {
        if is_taken[first] {
            continue;
        }
        is_taken[first] = true;
        let mut before = Vec::new();
        let mut at = first;
        while let Some(previous) = untaken_at(&ending_at, &ends[at][0], &is_taken) {
            is_taken[previous] = true;
            before.push(previous);
            at = previous;
        }
        let mut line: Vec<usize> = before.into_iter().rev().collect();
        line.push(first);
        let mut at = first;
        while let Some(next) = untaken_at(&beginning_at, &ends[at][1], &is_taken) {
            is_taken[next] = true;
            line.push(next);
            at = next;
        }
        let start = &ends[line[0]][0];
        let is_closed = corner_and_those_near(grid, &ends[at][1]).contains(start);
        lines.push((line, is_closed));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const CELLS_PER_SIDE: u32 = 16;
    /// Small enough that a cell is about 1 km across, so a drop of a kilometre is a cliff.
    const RADIUS_M: f64 = 10_000.0;
    const PLATEAU_M: i16 = 1_000;
    /// A rise much gentler than a cliff over cells 1 km across.
    const LOW_STEP_M: i16 = 100;
    const PLATEAU_COLUMNS: u32 = 8;

    /// Ground at nought but for a step of this height over the first columns of one face.
    fn step_heights(grid: CubeGrid, step_m: i16) -> Vec<i16> {
        (0..grid.sample_count())
            .map(|cell| {
                let (face, _, column) = grid.sample_at(cell);
                if face == Face::PlusX && column < PLATEAU_COLUMNS {
                    step_m
                } else {
                    0
                }
            })
            .collect()
    }

    #[test]
    fn a_plateau_steeper_than_a_cliff_is_ringed_by_one_cliff_with_its_foot_on_the_right() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let heights_m = step_heights(grid, PLATEAU_M);
        let lines = cliff_lines(grid, &heights_m, RADIUS_M);
        assert_eq!(lines.len(), 1, "one ring round the plateau");
        let ring = &lines[0];
        assert!(ring.is_closed);
        let plateau_sides = 2 * (PLATEAU_COLUMNS + CELLS_PER_SIDE) as usize;
        assert_eq!(ring.points.len(), plateau_sides);
        let height_at = |place: DVec3| {
            let (face, row, column) = grid.sample_containing(place);
            heights_m[grid.sample_index(face, row, column)]
        };
        let curve = ring.curve();
        let quarter_cell_rad = std::f64::consts::FRAC_PI_2 / f64::from(CELLS_PER_SIDE) / 4.0;
        for (segment, point) in ring.points.iter().enumerate() {
            assert_eq!(
                (point.top_elevation_m, point.foot_elevation_m),
                (f32::from(PLATEAU_M), 0.0)
            );
            let place = curve.place_at(segment, 0.0);
            let right = curve.right_at(segment, 0.0);
            let toward = |sign: f64| (place + right * sign * quarter_cell_rad).normalize();
            assert_eq!(
                (height_at(toward(1.0)), height_at(toward(-1.0))),
                (0, PLATEAU_M),
                "point {segment} has its foot on the left"
            );
        }
    }

    #[test]
    fn a_step_gentler_than_a_cliff_has_none() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let heights_m = step_heights(grid, LOW_STEP_M);
        assert!(cliff_lines(grid, &heights_m, RADIUS_M).is_empty());
    }
}
