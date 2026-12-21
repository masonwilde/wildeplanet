//! Which tiles of a grid a body of water lies in, its outline found as any line's is
//! ([`crate::tile_index`]).

use std::collections::HashSet;

use glam::DVec3;

use super::body::{WaterBody, arc_place};
use crate::cube::CubeGrid;
use crate::tile_index::{SIDE_STEPS, line_tiles, tile_stepped_from};

/// The tiles a body's outline runs in or beside, rising, each once.
pub(super) fn outline_tiles(grid: CubeGrid, body: &WaterBody) -> Vec<u32> {
    let sides: Vec<[DVec3; 2]> = body.sides().collect();
    let mut corners: Vec<DVec3> = sides.iter().map(|[from, _]| *from).collect();
    corners.extend(sides.last().map(|[_, to]| *to));
    line_tiles(grid, &corners, |side, share| {
        let [from, to] = sides[side];
        arc_place(from, to, share)
    })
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
            let (face, row, column) = grid.sample_at(beside as usize);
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
