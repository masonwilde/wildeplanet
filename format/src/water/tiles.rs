//! Which tiles of a grid a line or an outline on the sphere lies in.
//!
//! A line is looked at at places no further apart than half the narrowest tile's width, and
//! the tile of each place is taken with the eight round it. So every tile the line crosses is
//! found, with some it only passes near.

use std::collections::HashSet;
use std::f64::consts::FRAC_PI_2;

use glam::DVec3;

use super::body::{WaterBody, arc_place};
use crate::cube::{CubeGrid, Face};

/// How much narrower than the widest the narrowest tile of a grid is, at the least
/// (`CubeGrid`: 0.71 beside the middle of a face's edge).
const NARROWEST_TILE_SHARE: f64 = 0.7;

/// How many places a tile's width a line is looked at.
const PLACES_PER_TILE_WIDTH: f64 = 2.0;

/// The tiles sharing a side with a tile, as steps down the rows and along the columns.
const SIDE_STEPS: [(i64, i64); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

/// How many steps a stretch between two places of length one is looked at in, so that the
/// places looked at are near enough to find every tile a line between them crosses.
pub(super) fn step_count(grid: CubeGrid, from: DVec3, to: DVec3) -> u32 {
    let tile_width = FRAC_PI_2 / f64::from(grid.cells_per_side()) * NARROWEST_TILE_SHARE;
    let apart = tile_width / PLACES_PER_TILE_WIDTH;
    (from.angle_between(to) / apart).ceil().max(1.0) as u32
}

fn tile_at(grid: CubeGrid, tile: u32) -> (Face, u32, u32) {
    let side = grid.cells_per_side();
    let (face, within_face) = (tile / (side * side), tile % (side * side));
    (
        Face::ALL[face as usize],
        within_face / side,
        within_face % side,
    )
}

fn tile_stepped_from(grid: CubeGrid, tile: u32, (down, along): (i64, i64)) -> u32 {
    let (face, row, column) = tile_at(grid, tile);
    let (face, row, column) =
        grid.wrapped_sample(face, i64::from(row) + down, i64::from(column) + along);
    grid.sample_index(face, row, column) as u32
}

/// Adds the tile a place lies in and the eight round it.
pub(super) fn push_tiles_round(grid: CubeGrid, place: DVec3, into: &mut Vec<u32>) {
    let (face, row, column) = grid.sample_containing(place);
    let tile = grid.sample_index(face, row, column) as u32;
    let steps = (-1..=1).flat_map(|down| (-1..=1).map(move |along| (down, along)));
    into.extend(steps.map(|step| tile_stepped_from(grid, tile, step)));
}

/// The tiles a body's outline runs in or beside, rising, each once.
pub(super) fn outline_tiles(grid: CubeGrid, body: &WaterBody) -> Vec<u32> {
    let mut tiles = Vec::new();
    for [from, to] in body.sides() {
        let steps = step_count(grid, from, to);
        for step in 0..=steps {
            let share = f64::from(step) / f64::from(steps);
            push_tiles_round(grid, arc_place(from, to, share), &mut tiles);
        }
    }
    tiles.sort_unstable();
    tiles.dedup();
    tiles
}

/// The tiles a body's outline runs in or beside and the tiles wholly inside it, rising, each
/// once: every tile any of the body lies in.
///
/// A tile off the outline's own lies wholly inside the outline or wholly outside, and so does
/// every tile joined to it by sides without passing the outline's. So one tile beside the
/// outline's is asked for, and the rest inside follow from it.
pub(super) fn body_tiles(grid: CubeGrid, body: &WaterBody) -> Vec<u32> {
    let outline = outline_tiles(grid, body);
    let mut held: HashSet<u32> = outline.iter().copied().collect();
    let mut outside = HashSet::new();
    let mut inside_unspread = Vec::new();
    for &tile in &outline {
        for step in SIDE_STEPS {
            let beside = tile_stepped_from(grid, tile, step);
            if held.contains(&beside) || outside.contains(&beside) {
                continue;
            }
            let (face, row, column) = tile_at(grid, beside);
            if body.contains(grid.sample_direction(face, row, column)) {
                held.insert(beside);
                inside_unspread.push(beside);
            } else {
                outside.insert(beside);
            }
        }
    }
    while let Some(tile) = inside_unspread.pop() {
        for step in SIDE_STEPS {
            let beside = tile_stepped_from(grid, tile, step);
            if held.insert(beside) {
                inside_unspread.push(beside);
            }
        }
    }
    let mut tiles: Vec<u32> = held.into_iter().collect();
    tiles.sort_unstable();
    tiles
}
