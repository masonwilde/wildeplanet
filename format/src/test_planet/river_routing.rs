//! The test planet's rivers: its rain run downhill over its ground to the sea.
//!
//! The ground is taken on a grid of its own, no finer than [`ROUTING_CELLS_PER_SIDE`], and
//! flooded from the sea upward, lowest ground first, each cell draining to the cell the flood
//! reached it from. That is the priority flood of Barnes, Lehman and Mulla 2014 (remembered,
//! not read), which leads water out of every hollow over its lowest rim. A cell's flow is the
//! rain on it and on all that drains to it, less what goes back to the air. Cells carrying
//! [`MIN_RIVER_FLOW_M3_PER_S`] or more are river.
//!
//! The planet has no lakes. Where a river's way out of a hollow leads over higher ground, its
//! bed is cut down through that ground and stays as low as it has been upstream, so a bed
//! never rises and a hollow's rim is crossed by a gorge.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use super::climate::Climate;
use super::solid_elevation_m;
use crate::cube::{CubeGrid, Face};
use crate::deflate::{map_in_parallel, thread_count};
use crate::planet_ground::is_under_sea;
use crate::water::{Downstream, Reach, ReachPoint, Water};

/// The widest grid the water is routed on, in cells a face side. The rivers of a ground wider
/// than this are the same whatever its width.
const ROUTING_CELLS_PER_SIDE: u32 = 512;

/// How much of the rain on land runs off. A guess.
const RUNOFF_FRACTION: f64 = 0.5;

/// The least flow that is a river, in cubic metres a second. A knob: lower it for more and
/// smaller streams.
const MIN_RIVER_FLOW_M3_PER_S: f64 = 1.0;

const MM_PER_M: f64 = 1_000.0;
const SECONDS_PER_DAY: f64 = 86_400.0;

/// What a cell that drains to no other stores for the cell it drains to.
const NO_CELL: u32 = u32::MAX;

/// A grid's cells in grid order: face, row and column.
fn cell_places(grid: CubeGrid) -> Vec<(Face, u32, u32)> {
    let side = grid.cells_per_side();
    Face::ALL
        .into_iter()
        .flat_map(|face| {
            (0..side).flat_map(move |row| (0..side).map(move |column| (face, row, column)))
        })
        .collect()
}

/// The cells that touch a cell along a side or at a corner, each once.
fn neighbours(grid: CubeGrid, (face, row, column): (Face, u32, u32)) -> Vec<usize> {
    let here = grid.sample_index(face, row, column);
    let mut found = Vec::with_capacity(8);
    for row_step in -1..=1 {
        for column_step in -1..=1 {
            let (face, row, column) = grid.wrapped_sample(
                face,
                i64::from(row) + row_step,
                i64::from(column) + column_step,
            );
            let cell = grid.sample_index(face, row, column);
            if cell != here && !found.contains(&cell) {
                found.push(cell);
            }
        }
    }
    found
}

/// Which way the land's water runs.
struct Drainage {
    /// The cell each land cell drains to, [`NO_CELL`] for a cell of the sea.
    downstream: Vec<u32>,
    /// The land's cells, each after the cell it drains to.
    land_from_the_sea_up: Vec<u32>,
}

/// Floods the land from the sea, lowest ground first and, among ground as low, the ground
/// reached first, so water crosses a hollow by a short way to its rim.
fn drainage(grid: CubeGrid, places: &[(Face, u32, u32)], heights_m: &[i16]) -> Drainage {
    let mut downstream = vec![NO_CELL; heights_m.len()];
    let mut is_reached: Vec<bool> = heights_m
        .iter()
        .map(|&height_m| is_under_sea(height_m))
        .collect();
    let mut shore: BinaryHeap<Reverse<(i16, u32, u32)>> = BinaryHeap::new();
    let mut reached_count = 0u32;
    for (cell, _) in is_reached.iter().enumerate().filter(|(_, is_sea)| **is_sea) {
        shore.push(Reverse((0, reached_count, cell as u32)));
        reached_count += 1;
    }
    let mut land_from_the_sea_up = Vec::new();
    while let Some(Reverse((level_m, _, cell))) = shore.pop() {
        for neighbour in neighbours(grid, places[cell as usize]) {
            if !is_reached[neighbour] {
                is_reached[neighbour] = true;
                downstream[neighbour] = cell;
                land_from_the_sea_up.push(neighbour as u32);
                shore.push(Reverse((
                    level_m.max(heights_m[neighbour]),
                    reached_count,
                    neighbour as u32,
                )));
                reached_count += 1;
            }
        }
    }
    Drainage {
        downstream,
        land_from_the_sea_up,
    }
}

/// The rivers of the test planet of a seed and a radius under a climate, for a ground on this
/// grid. Where the planet has no sea it has no rivers.
pub fn rivers(seed: u32, radius_m: u32, climate: &Climate, ground_grid: CubeGrid) -> Water {
    let grid = CubeGrid::new(ground_grid.cells_per_side().min(ROUTING_CELLS_PER_SIDE));
    let places = cell_places(grid);
    let direction =
        |&(face, row, column): &(Face, u32, u32)| grid.sample_direction(face, row, column);
    let threads = thread_count();
    let heights_m: Vec<i16> = map_in_parallel(
        &places,
        threads,
        || (),
        |_, place| solid_elevation_m(direction(place), seed),
    );
    let radius_m = f64::from(radius_m);
    let runoff_m3_per_s: Vec<f64> = map_in_parallel(
        &places,
        threads,
        || (),
        |_, place| {
            let height_m = heights_m[grid.sample_index(place.0, place.1, place.2)];
            if is_under_sea(height_m) {
                return 0.0;
            }
            let (year, _) = climate.years(direction(place), f64::from(height_m));
            let rain_mm_per_day =
                year.rain_mm_per_day.iter().sum::<f64>() / year.rain_mm_per_day.len() as f64;
            let area_m2 = grid.cell_solid_angle(place.1, place.2) * radius_m * radius_m;
            RUNOFF_FRACTION * rain_mm_per_day / MM_PER_M / SECONDS_PER_DAY * area_m2
        },
    );

    let Drainage {
        downstream,
        land_from_the_sea_up,
    } = drainage(grid, &places, &heights_m);
    let land_from_the_tops_down = || land_from_the_sea_up.iter().rev().map(|&cell| cell as usize);

    let mut flow_m3_per_s = runoff_m3_per_s;
    for cell in land_from_the_tops_down() {
        flow_m3_per_s[downstream[cell] as usize] += flow_m3_per_s[cell];
    }
    let is_river =
        |cell: usize| downstream[cell] != NO_CELL && flow_m3_per_s[cell] >= MIN_RIVER_FLOW_M3_PER_S;

    let mut bed_m: Vec<f32> = heights_m
        .iter()
        .map(|&height_m| f32::from(height_m.max(0)))
        .collect();
    let mut rivers_in = vec![0u8; heights_m.len()];
    for cell in land_from_the_tops_down().filter(|&cell| is_river(cell)) {
        let below = downstream[cell] as usize;
        bed_m[below] = bed_m[below].min(bed_m[cell]);
        rivers_in[below] += 1;
    }

    let point = |cell: usize, flow_from: usize| ReachPoint {
        direction: direction(&places[cell]).as_vec3().to_array(),
        bed_elevation_m: bed_m[cell],
        flow_m3_per_s: flow_m3_per_s[flow_from] as f32,
    };
    let starts_reach = |cell: usize| is_river(cell) && rivers_in[cell] != 1;
    let starts: Vec<usize> = (0..heights_m.len())
        .filter(|&cell| starts_reach(cell))
        .collect();
    let mut reach_from = vec![NO_CELL; heights_m.len()];
    for (reach, &start) in starts.iter().enumerate() {
        reach_from[start] = reach as u32;
    }
    let reaches = starts
        .iter()
        .map(|&start| {
            let mut points = vec![point(start, start)];
            let mut cell = start;
            loop {
                let below = downstream[cell] as usize;
                if !is_river(below) {
                    points.push(point(below, cell));
                    return Reach {
                        points,
                        downstream: Downstream::Nothing,
                    };
                }
                points.push(point(below, below));
                if starts_reach(below) {
                    return Reach {
                        points,
                        downstream: Downstream::Reach(reach_from[below]),
                    };
                }
                cell = below;
            }
        })
        .collect();
    Water {
        reaches,
        bodies: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use glam::DVec3;

    use super::*;
    use crate::orbit::Orbit;

    const RADIUS_M: u32 = 166_886;

    fn point_direction(point: &ReachPoint) -> DVec3 {
        DVec3::from(point.direction.map(f64::from))
    }

    fn rivers_of(seed: u32) -> Water {
        let grid = CubeGrid::new(64);
        let climate = Climate::new(seed, &Orbit::EARTH, grid).unwrap();
        rivers(seed, RADIUS_M, &climate, grid)
    }

    #[test]
    fn the_planet_has_rivers_a_file_takes_and_a_seed_has_its_own() {
        let rivers = rivers_of(3);
        assert!(
            rivers.reaches.len() > 10,
            "{} reaches",
            rivers.reaches.len()
        );
        rivers.validate().unwrap();
        assert_eq!(rivers, rivers_of(3));
        assert_ne!(rivers, rivers_of(4));
    }

    #[test]
    fn a_river_runs_over_land_to_the_sea_and_never_over_its_ground() {
        let rivers = rivers_of(3);
        for reach in &rivers.reaches {
            let (last, upstream) = reach.points.split_last().unwrap();
            for point in upstream {
                let ground_m = solid_elevation_m(point_direction(point), 3);
                assert!(!is_under_sea(ground_m), "a river in the sea");
                assert!(point.bed_elevation_m <= f32::from(ground_m));
            }
            if reach.downstream == Downstream::Nothing {
                let ground_m = solid_elevation_m(point_direction(last), 3);
                assert!(
                    is_under_sea(ground_m),
                    "a river ends on land at {ground_m} m"
                );
                assert_eq!(last.bed_elevation_m, 0.0);
            }
        }
    }

    #[test]
    fn a_river_carries_more_the_further_down_it_runs_and_most_below_where_others_join() {
        let rivers = rivers_of(3);
        let mut joined = 0;
        for reach in &rivers.reaches {
            let flows: Vec<f32> = reach
                .points
                .iter()
                .map(|point| point.flow_m3_per_s)
                .collect();
            assert!(flows.windows(2).all(|pair| pair[0] <= pair[1]), "{flows:?}");
            assert!(flows[0] >= MIN_RIVER_FLOW_M3_PER_S as f32);
            if let Downstream::Reach(downstream) = reach.downstream {
                joined += 1;
                let before_the_meeting = flows[flows.len() - 2];
                let after = rivers.reaches[downstream as usize].points[0].flow_m3_per_s;
                assert!(after > before_the_meeting);
            }
        }
        assert!(joined > 0, "no reach flows into another");
    }

    #[test]
    fn a_cell_touches_eight_others_or_seven_at_a_corner_of_the_cube() {
        let grid = CubeGrid::new(4);
        assert_eq!(neighbours(grid, (Face::PlusX, 1, 1)).len(), 8);
        assert_eq!(neighbours(grid, (Face::PlusX, 0, 2)).len(), 8);
        assert_eq!(neighbours(grid, (Face::PlusX, 0, 0)).len(), 7);
    }
}
