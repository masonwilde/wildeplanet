//! The test planet's ridges and valley floors, at the size [`RIDGE_HALF_WIDTH_M`] says. The
//! ground is first smoothed twice, each cell the mean of a square of cells that half width
//! either side, so a crest is the ridge's and not every bump's on it: the noise has crests at
//! every size, and unsmoothed they break every few cells whatever the grid. Twice and not once
//! because one square's mean lets ripples finer than itself through, and they break the crests
//! (measured on the default planet, 2026-12-21: smoothed once the longest ridge ran 127 cells,
//! twice 353).
//!
//! A cell is on a crest where, across it the way it stands sharpest over the smoothed ground
//! the half width either side, it is higher than both cells beside it, and stands at least
//! [`MIN_RIDGE_SHARPNESS_M`] over that ground. Taking each cell's own sharpest way keeps a
//! crest one cell wide, for where a crest runs between two cells only the higher is higher
//! than both its neighbours across it. Crest cells that touch are walked into lines through
//! their middles, their heights the smoothed ground's, and a line shorter than the ridge is
//! wide is a hill and dropped. A valley floor is a ridge of the ground turned upside down.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::f64::consts::FRAC_PI_2;

use super::landforms::{RIDGE_KIND, VALLEY_FLOOR_KIND, face_rows, middle};
use crate::cube::{CubeGrid, Face};
use crate::deflate::{map_in_parallel, thread_count};
use crate::landforms::{LandformLine, LandformPoint};

/// Half the width of the ridges and valleys marked, in metres: the ground is smoothed over it
/// and a crest's sides are taken this far out. Mason's choice (2026-12-21), ridges a walker
/// would name.
const RIDGE_HALF_WIDTH_M: f64 = 1_000.0;

/// How far a crest stands over the mean of its sides, in metres, for it to be a ridge. A guess,
/// to be set by measuring.
const MIN_RIDGE_SHARPNESS_M: f64 = 20.0;

/// The two ways across a cell, along its row and down its column, each the step to one of the
/// two cells beside it that way, the other being the step back. Not the diagonals: across a
/// diagonal the cells at a plateau's corner, sloping away one side and dropping the other, stand
/// over both their neighbours, and a crest running slantwise is found across a side as well.
const WAYS_ACROSS: [(i64, i64); 2] = [(0, 1), (1, 0)];

/// The steps to the four cells across a cell's sides.
const SIDE_STEPS: [(i64, i64); 4] = [(-1, 0), (0, 1), (1, 0), (0, -1)];

/// The steps to the four cells across a cell's corners.
const CORNER_STEPS: [(i64, i64); 4] = [(-1, -1), (-1, 1), (1, 1), (1, -1)];

/// A cell on a crest, its height and the mean of its sides the way it stands sharpest, in the
/// smoothed ground the crest was found in.
#[derive(Clone, Copy)]
struct CrestCell {
    cell: usize,
    height_m: f64,
    sides_mean_m: f64,
}

/// The ridges of ground standing at these heights on a grid, one a cell in grid order, on a
/// planet of this radius.
pub(super) fn ridge_lines(grid: CubeGrid, heights_m: &[i16], radius_m: f64) -> Vec<LandformLine> {
    let heights_m: Vec<f64> = heights_m.iter().map(|&height_m| f64::from(height_m)).collect();
    crest_lines(grid, &heights_m, radius_m, RIDGE_KIND, |crest| {
        (crest.height_m, crest.sides_mean_m)
    })
}

/// The valley floors of ground standing at these heights on a grid, on a planet of this
/// radius: the ridges of the ground turned upside down, their heights turned back.
pub(super) fn valley_floor_lines(
    grid: CubeGrid,
    heights_m: &[i16],
    radius_m: f64,
) -> Vec<LandformLine> {
    let depths_m: Vec<f64> = heights_m.iter().map(|&height_m| -f64::from(height_m)).collect();
    crest_lines(grid, &depths_m, radius_m, VALLEY_FLOOR_KIND, |crest| {
        (-crest.sides_mean_m, -crest.height_m)
    })
}

/// The crests of ground at these heights, as lines of a kind whose top and foot a crest cell
/// gives.
fn crest_lines(
    grid: CubeGrid,
    heights_m: &[f64],
    radius_m: f64,
    kind: u8,
    top_and_foot_m: impl Fn(&CrestCell) -> (f64, f64),
) -> Vec<LandformLine> {
    let cell_width_m = radius_m * FRAC_PI_2 / f64::from(grid.cells_per_side());
    let half_width_cells = (RIDGE_HALF_WIDTH_M / cell_width_m).round() as i64;
    let sides_out = half_width_cells.max(1);
    let smoothed_once_m = smoothed(grid, heights_m, half_width_cells);
    let smoothed_m = smoothed(grid, &smoothed_once_m, half_width_cells);
    let crests: Vec<CrestCell> = map_in_parallel(
        &face_rows(grid),
        thread_count(),
        || (),
        |_, &(face, row)| {
            (0..grid.cells_per_side())
                .filter_map(|column| {
                    crest_cell(grid, &smoothed_m, sides_out, (face, row, column))
                })
                .collect::<Vec<CrestCell>>()
        },
    )
    .concat();
    let shortest_cells = 2 * sides_out as usize + 1;
    walked_lines(&touching(grid, &crests))
        .into_iter()
        .filter(|(line, _)| line.len() >= shortest_cells)
        .map(|(line, is_closed)| LandformLine {
            kind,
            is_closed,
            points: line
                .iter()
                .map(|&crest| {
                    let crest = &crests[crest];
                    let (top_m, foot_m) = top_and_foot_m(crest);
                    LandformPoint {
                        direction: middle(grid, crest.cell).as_vec3().to_array(),
                        top_elevation_m: top_m as f32,
                        foot_elevation_m: foot_m as f32,
                    }
                })
                .collect(),
        })
        .collect()
}

/// The cell a step from this one, across a face's edge where it runs off.
fn cell_stepped(grid: CubeGrid, (face, row, column): (Face, u32, u32), step: (i64, i64)) -> usize {
    let (face, row, column) =
        grid.wrapped_sample(face, i64::from(row) + step.0, i64::from(column) + step.1);
    grid.sample_index(face, row, column)
}

/// The heights smoothed: each cell the mean of the square of cells this many either side of it,
/// stepping across a face's edge where the square runs off.
fn smoothed(grid: CubeGrid, heights_m: &[f64], half_width_cells: i64) -> Vec<f64> {
    let steps = -half_width_cells..=half_width_cells;
    let square_cells = steps.clone().count().pow(2) as f64;
    map_in_parallel(
        &face_rows(grid),
        thread_count(),
        || (),
        |_, &(face, row)| {
            (0..grid.cells_per_side())
                .map(|column| {
                    let total_m: f64 = steps
                        .clone()
                        .flat_map(|down| steps.clone().map(move |along| (down, along)))
                        .map(|step| heights_m[cell_stepped(grid, (face, row, column), step)])
                        .sum();
                    total_m / square_cells
                })
                .collect::<Vec<f64>>()
        },
    )
    .concat()
}

/// The cell as a crest cell, if it is one, its sides taken this many cells out.
fn crest_cell(
    grid: CubeGrid,
    heights_m: &[f64],
    sides_out: i64,
    place: (Face, u32, u32),
) -> Option<CrestCell> {
    let (face, row, column) = place;
    let cell = grid.sample_index(face, row, column);
    let height_m = heights_m[cell];
    let (sharpest_m, beside_m) = WAYS_ACROSS
        .iter()
        .filter_map(|&(down, along)| {
            let one = cell_stepped(grid, place, (down, along));
            let other = cell_stepped(grid, place, (-down, -along));
            let sides = [
                cell_stepped(grid, place, (down * sides_out, along * sides_out)),
                cell_stepped(grid, place, (-down * sides_out, -along * sides_out)),
            ];
            (one != cell && other != cell).then(|| {
                let sides_mean_m = (heights_m[sides[0]] + heights_m[sides[1]]) / 2.0;
                (height_m - sides_mean_m, [heights_m[one], heights_m[other]])
            })
        })
        .max_by(|(one_m, _), (other_m, _)| one_m.total_cmp(other_m))?;
    let is_crest = beside_m.iter().all(|&beside| height_m > beside)
        && sharpest_m >= MIN_RIDGE_SHARPNESS_M;
    is_crest.then_some(CrestCell {
        cell,
        height_m,
        sides_mean_m: height_m - sharpest_m,
    })
}

/// Which crest cells touch, by their places in the list: across a side, or across a corner
/// where neither cell across the sides between them is a crest cell too, so three cells in an
/// L are a line and not a ring. Each cell's list rises, so the lines are walked the same way
/// every run.
fn touching(grid: CubeGrid, crests: &[CrestCell]) -> Vec<Vec<usize>> {
    let crest_at: HashMap<usize, usize> = crests
        .iter()
        .enumerate()
        .map(|(crest, at)| (at.cell, crest))
        .collect();
    let mut pairs: BTreeSet<(usize, usize)> = BTreeSet::new();
    for (crest, at) in crests.iter().enumerate() {
        let place = grid.sample_at(at.cell);
        let crest_stepped = |step| crest_at.get(&cell_stepped(grid, place, step)).copied();
        let across_sides = SIDE_STEPS.iter().filter_map(|&step| crest_stepped(step));
        let across_corners = CORNER_STEPS.iter().filter_map(|&(down, along)| {
            let is_joined_by_a_side =
                crest_stepped((down, 0)).is_some() || crest_stepped((0, along)).is_some();
            if is_joined_by_a_side {
                None
            } else {
                crest_stepped((down, along))
            }
        });
        for other in across_sides.chain(across_corners) {
            if other != crest {
                pairs.insert((crest.min(other), crest.max(other)));
            }
        }
    }
    let mut touching = vec![Vec::new(); crests.len()];
    for (one, other) in pairs {
        touching[one].push(other);
        touching[other].push(one);
    }
    touching
}

/// The lines through a graph of cells, each the cells in order and whether it closes on
/// itself. A line runs between two cells that are not in the middle of one, an end or a fork,
/// through cells each touching two; a fork begins a line down each of its branches. What is
/// left is rings, each walked from any of its cells.
fn walked_lines(touching: &[Vec<usize>]) -> Vec<(Vec<usize>, bool)> {
    let is_in_a_line = |cell: usize| touching[cell].len() == 2;
    let mut walked = WalkedSteps::default();
    let mut lines = Vec::new();
    let ends = (0..touching.len()).filter(|&cell| !is_in_a_line(cell));
    for end in ends {
        if touching[end].is_empty() {
            lines.push((vec![end], false));
        }
        for &first in &touching[end] {
            if !walked.walk(end, first) {
                continue;
            }
            let mut line = vec![end, first];
            let mut at = first;
            while is_in_a_line(at) {
                let Some(next) = walked.next_from(at, &touching[at]) else {
                    break;
                };
                line.push(next);
                at = next;
            }
            lines.push((line, false));
        }
    }
    for start in 0..touching.len() {
        let mut ring = vec![start];
        let mut at = start;
        while let Some(next) = walked.next_from(at, &touching[at]) {
            if next == start {
                break;
            }
            ring.push(next);
            at = next;
        }
        if ring.len() > 1 {
            lines.push((ring, true));
        }
    }
    lines
}

/// The steps between touching cells a walk has taken, each either way at once.
#[derive(Default)]
struct WalkedSteps(HashSet<(usize, usize)>);

impl WalkedSteps {
    /// Takes the step between two cells, saying whether it was not taken before.
    fn walk(&mut self, from: usize, to: usize) -> bool {
        self.0.insert((from.min(to), from.max(to)))
    }

    /// Takes the first step from a cell to one it touches not yet taken, and gives that cell.
    fn next_from(&mut self, at: usize, touching: &[usize]) -> Option<usize> {
        let next = touching
            .iter()
            .copied()
            .find(|&next| !self.0.contains(&(at.min(next), at.max(next))))?;
        self.walk(at, next);
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_planet::solid_elevation_m;

    const CELLS_PER_SIDE: u32 = 16;
    /// A planet whose cells are as wide as a ridge's half width, so the ground is smoothed over
    /// a cell either side.
    const RADIUS_M: f64 = RIDGE_HALF_WIDTH_M * CELLS_PER_SIDE as f64 / FRAC_PI_2;
    /// The row the tent's crest runs along, and how far its slopes reach either side.
    const CREST_ROW: u32 = 8;
    const SLOPE_ROWS: u32 = 6;
    /// The tent's columns, inside the face so its crest ends there and not at the face's edge.
    const TENT_COLUMNS: std::ops::RangeInclusive<u32> = 1..=14;
    /// A tent's rise a row: smoothed, a crest a third of it over its sides, well past a ridge's
    /// sharpness and well short of it.
    const STEEP_RISE_M: i16 = 100;
    const GENTLE_RISE_M: i16 = 10;
    /// A notch in the crest one cell wide, deeper than the crest stands over its sides, in the
    /// tent's middle, where what smoothing spreads of it falls short of the ends.
    const NOTCH_COLUMN: u32 = 8;
    const NOTCH_DEPTH_M: i16 = 300;

    /// Ground at nought but for a tent on one face, rising this much a row toward its crest.
    fn tent_heights(grid: CubeGrid, rise_m: i16) -> Vec<i16> {
        (0..grid.sample_count())
            .map(|cell| {
                let (face, row, column) = grid.sample_at(cell);
                let rows_from_crest = row.abs_diff(CREST_ROW);
                let is_on_tent = face == Face::PlusX
                    && TENT_COLUMNS.contains(&column)
                    && rows_from_crest <= SLOPE_ROWS;
                if is_on_tent {
                    rise_m * (SLOPE_ROWS - rows_from_crest) as i16
                } else {
                    0
                }
            })
            .collect()
    }

    /// Asserts each point's top stands over its foot and no higher than the ground's highest.
    fn assert_heights_within(line: &LandformLine, highest_m: f32) {
        for point in &line.points {
            assert!(point.top_elevation_m > point.foot_elevation_m);
            assert!(point.top_elevation_m <= highest_m);
        }
    }

    fn crest_cells(grid: CubeGrid, line: &LandformLine) -> Vec<(Face, u32, u32)> {
        line.points
            .iter()
            .map(|point| grid.sample_containing(point.place()))
            .collect()
    }

    #[test]
    fn a_tent_has_one_ridge_along_its_crest_and_no_valley_floor() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let heights_m = tent_heights(grid, STEEP_RISE_M);
        let ridges = ridge_lines(grid, &heights_m, RADIUS_M);
        assert_eq!(ridges.len(), 1);
        assert!(
            crest_cells(grid, &ridges[0])
                .iter()
                .all(|&(face, row, _)| (face, row) == (Face::PlusX, CREST_ROW))
        );
        assert_heights_within(&ridges[0], f32::from(STEEP_RISE_M) * SLOPE_ROWS as f32);
        assert!(valley_floor_lines(grid, &heights_m, RADIUS_M).is_empty());
    }

    #[test]
    fn a_crest_notched_narrower_than_a_ridge_is_one_ridge() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let mut heights_m = tent_heights(grid, STEEP_RISE_M);
        heights_m[grid.sample_index(Face::PlusX, CREST_ROW, NOTCH_COLUMN)] -= NOTCH_DEPTH_M;
        let ridges = ridge_lines(grid, &heights_m, RADIUS_M);
        assert_eq!(ridges.len(), 1);
        assert!(
            crest_cells(grid, &ridges[0])
                .iter()
                .any(|&(_, _, column)| column == NOTCH_COLUMN)
        );
    }

    #[test]
    fn a_tent_upside_down_has_one_valley_floor_along_its_trough_and_no_ridge() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let heights_m: Vec<i16> = tent_heights(grid, STEEP_RISE_M)
            .iter()
            .map(|height_m| -height_m)
            .collect();
        let floors = valley_floor_lines(grid, &heights_m, RADIUS_M);
        assert_eq!(floors.len(), 1);
        assert!(
            crest_cells(grid, &floors[0])
                .iter()
                .all(|&(face, row, _)| (face, row) == (Face::PlusX, CREST_ROW))
        );
        assert_heights_within(&floors[0], 0.0);
        assert!(ridge_lines(grid, &heights_m, RADIUS_M).is_empty());
    }

    #[test]
    fn a_tent_gentler_than_a_ridge_has_none() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let heights_m = tent_heights(grid, GENTLE_RISE_M);
        assert!(ridge_lines(grid, &heights_m, RADIUS_M).is_empty());
    }

    #[test]
    fn the_same_ground_gives_the_same_ridges_every_time() {
        const NOISE_CELLS_PER_SIDE: u32 = 128;
        const NOISE_RADIUS_M: f64 = 333_772.0;
        let grid = CubeGrid::new(NOISE_CELLS_PER_SIDE);
        let heights_m: Vec<i16> = (0..grid.sample_count())
            .map(|cell| {
                let (face, row, column) = grid.sample_at(cell);
                solid_elevation_m(grid.sample_direction(face, row, column), 1, grid)
            })
            .collect();
        let ridges = ridge_lines(grid, &heights_m, NOISE_RADIUS_M);
        assert!(ridges.len() > 1);
        assert_eq!(ridge_lines(grid, &heights_m, NOISE_RADIUS_M), ridges);
    }

    #[test]
    fn a_fork_begins_a_line_down_each_branch() {
        let fork = 0;
        let arms = [[1, 2, 3], [4, 5, 6], [7, 8, 9]];
        let mut touching = vec![Vec::new(); 10];
        for arm in arms {
            let mut at = fork;
            for cell in arm {
                touching[at].push(cell);
                touching[cell].push(at);
                at = cell;
            }
        }
        let mut lines = walked_lines(&touching);
        lines.sort();
        let mut expected: Vec<(Vec<usize>, bool)> = arms
            .iter()
            .map(|arm| {
                let mut line = vec![fork];
                line.extend(arm);
                (line, false)
            })
            .collect();
        expected.sort();
        assert_eq!(lines, expected);
    }

    #[test]
    fn a_loop_of_cells_is_walked_as_one_closed_line() {
        let ring = [0, 1, 2, 3, 4];
        let touching: Vec<Vec<usize>> = ring
            .iter()
            .map(|&cell| vec![(cell + ring.len() - 1) % ring.len(), (cell + 1) % ring.len()])
            .collect();
        let lines = walked_lines(&touching);
        assert_eq!(lines.len(), 1);
        let (line, is_closed) = &lines[0];
        assert!(is_closed);
        assert_eq!(line.len(), ring.len());
    }

    #[test]
    fn three_crest_cells_in_an_l_touch_as_a_line_and_not_a_ring() {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let crests: Vec<CrestCell> = [(4, 4), (4, 5), (5, 5)]
            .into_iter()
            .map(|(row, column)| CrestCell {
                cell: grid.sample_index(Face::PlusX, row, column),
                height_m: 0.0,
                sides_mean_m: 0.0,
            })
            .collect();
        let touching = touching(grid, &crests);
        let mut counts: Vec<usize> = touching.iter().map(Vec::len).collect();
        counts.sort();
        assert_eq!(counts, [1, 1, 2]);
    }
}
