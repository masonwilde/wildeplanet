//! The test planet's rivers: its rain run downhill over its ground to the sea.
//!
//! The ground is taken on a grid of its own, no finer than [`ROUTING_CELLS_PER_SIDE`], and
//! flooded from the sea upward, lowest ground first, each cell draining to the cell the flood
//! reached it from. That is the priority flood of Barnes, Lehman and Mulla 2014 (remembered,
//! not read), which leads water out of every hollow over its lowest rim. A cell's flow is the
//! rain on it and on all that drains to it, less what goes back to the air. Cells carrying
//! [`MIN_RIVER_FLOW_M3_PER_S`] or more are river.
//!
//! Ground the flood stands over at one level, of more than [`MIN_LAKE_CELLS`] cells joined by
//! their sides, is a lake: its water stands at that level, its outline follows the ground's
//! contour at that level round its cells,
//! the rivers that reach it end in it and one river leaves it, by the first of its cells the
//! flood reached. The ground under it is left as it was. A
//! smaller hollow has no lake: the river's bed is cut down through its rim and stays as low
//! as it has been upstream, so a bed never rises and the rim is crossed by a gorge.
//!
//! Each cell of the routing's grid says where its water goes, as a `drains_to` field.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::io;

use glam::DVec3;

use super::climate::Climate;
use super::solid_elevation_m;
use crate::cube::{CubeGrid, Face};
use crate::deflate::{map_in_parallel, thread_count};
use crate::drains_to::{self, DrainsTo};
use crate::field::{Field, Values};
use crate::planet_ground::is_under_sea;
use crate::water::{Downstream, Reach, ReachPoint, Water, WaterBody};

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

/// The most cells joined by their sides a flooded hollow has and holds no lake. A guess, and
/// a knob: lower it for more and smaller lakes.
const MIN_LAKE_CELLS: usize = 4;

/// What a cell that drains to no other stores for the cell it drains to.
const NO_CELL: u32 = u32::MAX;

/// What a cell in no lake stores for its lake.
const NO_LAKE: u32 = u32::MAX;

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
    /// How high water must stand on each cell to run on to the sea: the cell's own height, or
    /// the height of the rim of the hollow it lies in where that is higher.
    level_m: Vec<i16>,
    /// The land's cells, each after the cell it drains to.
    land_from_the_sea_up: Vec<u32>,
}

/// Floods the land from the sea, lowest ground first and, among ground as low, the ground
/// reached first, so water crosses a hollow by a short way to its rim.
fn drainage(grid: CubeGrid, places: &[(Face, u32, u32)], heights_m: &[i16]) -> Drainage {
    let mut downstream = vec![NO_CELL; heights_m.len()];
    let mut level_m = vec![0; heights_m.len()];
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
    while let Some(Reverse((level_here_m, _, cell))) = shore.pop() {
        for neighbour in neighbours(grid, places[cell as usize]) {
            if !is_reached[neighbour] {
                is_reached[neighbour] = true;
                downstream[neighbour] = cell;
                level_m[neighbour] = level_here_m.max(heights_m[neighbour]);
                land_from_the_sea_up.push(neighbour as u32);
                shore.push(Reverse((
                    level_m[neighbour],
                    reached_count,
                    neighbour as u32,
                )));
                reached_count += 1;
            }
        }
    }
    Drainage {
        downstream,
        level_m,
        land_from_the_sea_up,
    }
}

/// One side of a cell.
struct CellSide {
    /// The side's two ends, each said by the cells that meet there, which every cell at the
    /// corner says alike.
    ends: [Vec<usize>; 2],
    /// The cell across the side.
    neighbour: usize,
}

impl CellSide {
    fn is_side_between(&self, ends: &[Vec<usize>; 2]) -> bool {
        self.ends.iter().all(|end| ends.contains(end))
    }
}

/// A cell's four sides. Each is the two corners it runs between, as steps down the rows and
/// along the columns from the cell's least corner, and the step to the cell across it.
const CELL_SIDES: [([(u32, u32); 2], (i64, i64)); 4] = [
    ([(0, 0), (0, 1)], (-1, 0)),
    ([(0, 1), (1, 1)], (0, 1)),
    ([(1, 1), (1, 0)], (1, 0)),
    ([(1, 0), (0, 0)], (0, -1)),
];

fn cell_sides(grid: CubeGrid, (face, row, column): (Face, u32, u32)) -> [CellSide; 4] {
    CELL_SIDES.map(|(corners, (row_step, column_step))| {
        let corners = corners.map(|(down, along)| (row + down, column + along));
        let (neighbour_face, neighbour_row, neighbour_column) = grid.wrapped_sample(
            face,
            i64::from(row) + row_step,
            i64::from(column) + column_step,
        );
        CellSide {
            ends: corners.map(|(row, column)| grid.samples_meeting_at_corner(face, row, column)),
            neighbour: grid.sample_index(neighbour_face, neighbour_row, neighbour_column),
        }
    })
}

/// The closed lines that bound some cells joined by their sides, each as the sides it runs
/// along in order, a side said by the cell inside it and the cell outside: the line round the
/// outside, and one round each hole. Where two of the cells meet only at a corner a line
/// passes that corner twice and does not cross itself there.
fn bounding_lines(
    grid: CubeGrid,
    places: &[(Face, u32, u32)],
    cells: &[usize],
    is_among: impl Fn(usize) -> bool,
) -> Vec<Vec<(usize, usize)>> {
    let mut walked: HashSet<(usize, usize)> = HashSet::new();
    let mut lines = Vec::new();
    for &first_cell in cells {
        for first_side in 0..CELL_SIDES.len() {
            let is_bounding = !is_among(cell_sides(grid, places[first_cell])[first_side].neighbour);
            if !is_bounding || walked.contains(&(first_cell, first_side)) {
                continue;
            }
            let mut sides_along = Vec::new();
            let (mut cell, mut side, mut toward) = (first_cell, first_side, 1);
            loop {
                walked.insert((cell, side));
                let sides = cell_sides(grid, places[cell]);
                let corner = sides[side].ends[toward].clone();
                sides_along.push((cell, sides[side].neighbour));
                let mut came_along = sides[side].ends.clone();
                loop {
                    let sides = cell_sides(grid, places[cell]);
                    let onward = (0..CELL_SIDES.len())
                        .find(|&side| {
                            let side = &sides[side];
                            side.ends.contains(&corner) && !side.is_side_between(&came_along)
                        })
                        .expect("two of a cell's sides meet at each of its corners");
                    if !is_among(sides[onward].neighbour) {
                        side = onward;
                        toward = usize::from(sides[onward].ends[0] == corner);
                        break;
                    }
                    came_along = sides[onward].ends.clone();
                    cell = sides[onward].neighbour;
                }
                if (cell, side) == (first_cell, first_side) {
                    break;
                }
            }
            lines.push(sides_along);
        }
    }
    lines
}

/// A hollow of the land, and the lake it holds where it is fed.
struct Lake {
    /// The lake's cell the water leaves by, over the hollow's rim.
    last_cell: usize,
    /// How high the rim stands, which is how high the water does.
    level_m: i16,
    cells: Vec<usize>,
}

/// How much water runs through each cell: what runs off it and off every cell that drains to
/// it, in cubic metres a second.
fn flows_m3_per_s(drainage: &Drainage, runoff_m3_per_s: &[f64]) -> Vec<f64> {
    let mut flow_m3_per_s = runoff_m3_per_s.to_vec();
    for &cell in drainage.land_from_the_sea_up.iter().rev() {
        flow_m3_per_s[drainage.downstream[cell as usize] as usize] += flow_m3_per_s[cell as usize];
    }
    flow_m3_per_s
}

/// The lakes of the land: each of the [`hollows`] that at least [`MIN_RIVER_FLOW_M3_PER_S`]
/// leaves once it is full, the rain on it and all that runs into it. A hollow fed less stays
/// dry. Gives too the lake each cell lies in, [`NO_LAKE`] for none.
///
/// A lake's cells are made to drain by one cell, the first of them the flood reached: every
/// other of its cells that drained out of the lake drains to that one. A hollow left dry
/// drains as the flood had it, which can send some of its water another way than its lake
/// would have, so the hollows are weighed again until every one kept is fed.
fn lakes(
    grid: CubeGrid,
    places: &[(Face, u32, u32)],
    heights_m: &[i16],
    runoff_m3_per_s: &[f64],
    drainage: &mut Drainage,
) -> (Vec<Lake>, Vec<u32>) {
    let mut lakes = hollows(grid, places, heights_m, drainage);
    let flooded_downstream = drainage.downstream.clone();
    loop {
        drainage.downstream.copy_from_slice(&flooded_downstream);
        let lake_of = drain_each_by_its_last_cell(&lakes, drainage);
        let flow_m3_per_s = flows_m3_per_s(drainage, runoff_m3_per_s);
        let weighed_count = lakes.len();
        lakes.retain(|lake| flow_m3_per_s[lake.last_cell] >= MIN_RIVER_FLOW_M3_PER_S);
        if lakes.len() == weighed_count {
            return (lakes, lake_of);
        }
    }
}

/// Makes every cell of each lake that drains out of it drain by the lake's last cell, and
/// gives the lake each cell lies in, [`NO_LAKE`] for none.
fn drain_each_by_its_last_cell(lakes: &[Lake], drainage: &mut Drainage) -> Vec<u32> {
    let mut lake_of = vec![NO_LAKE; drainage.downstream.len()];
    for (number, lake) in lakes.iter().enumerate() {
        lake.cells
            .iter()
            .for_each(|&cell| lake_of[cell] = number as u32);
    }
    for (number, lake) in lakes.iter().enumerate() {
        for &cell in &lake.cells {
            let drains_out = lake_of[drainage.downstream[cell] as usize] != number as u32;
            if drains_out && cell != lake.last_cell {
                drainage.downstream[cell] = lake.last_cell as u32;
            }
        }
    }
    lake_of
}

/// The hollows that could hold a lake: each stretch of ground the flood stands over at one
/// level, of more than [`MIN_LAKE_CELLS`] cells joined by their sides.
fn hollows(
    grid: CubeGrid,
    places: &[(Face, u32, u32)],
    heights_m: &[i16],
    drainage: &Drainage,
) -> Vec<Lake> {
    let level_m = &drainage.level_m;
    let is_flooded = |cell: usize| level_m[cell] > heights_m[cell];
    let mut lakes = Vec::new();
    let mut is_looked_at = vec![false; heights_m.len()];
    for &first_cell in &drainage.land_from_the_sea_up {
        let first_cell = first_cell as usize;
        if !is_flooded(first_cell) || is_looked_at[first_cell] {
            continue;
        }
        is_looked_at[first_cell] = true;
        let mut cells = vec![first_cell];
        let mut unspread = vec![first_cell];
        while let Some(cell) = unspread.pop() {
            for side in cell_sides(grid, places[cell]) {
                let beside = side.neighbour;
                let is_of_the_same_water =
                    is_flooded(beside) && level_m[beside] == level_m[first_cell];
                if is_of_the_same_water && !is_looked_at[beside] {
                    is_looked_at[beside] = true;
                    cells.push(beside);
                    unspread.push(beside);
                }
            }
        }
        if cells.len() > MIN_LAKE_CELLS {
            lakes.push(Lake {
                last_cell: first_cell,
                level_m: level_m[first_cell],
                cells,
            });
        }
    }
    lakes
}

/// Where a lake's outline crosses from a cell of the lake to the cell beyond: where the ground,
/// taken as running straight between the two cells' middles, stands at the lake's level. Where
/// the cell beyond does not stand that high, or is another lake's, the outline crosses half way,
/// on the side between them, so two lakes' outlines never cross.
fn shore_point(
    middle_inside: DVec3,
    middle_beyond: DVec3,
    inside_m: i16,
    beyond_m: i16,
    level_m: i16,
    is_beyond_in_a_lake: bool,
) -> DVec3 {
    let share = if beyond_m >= level_m && !is_beyond_in_a_lake {
        (f64::from(level_m) - f64::from(inside_m)) / (f64::from(beyond_m) - f64::from(inside_m))
    } else {
        HALF_WAY
    };
    middle_inside.lerp(middle_beyond, share).normalize()
}

const HALF_WAY: f64 = 0.5;

/// The outline of a lake: the ground's contour at the lake's level round the outside of its
/// cells, a point on each side its cells show to the ground beyond ([`shore_point`]).
fn outline(
    grid: CubeGrid,
    places: &[(Face, u32, u32)],
    heights_m: &[i16],
    lake: &Lake,
    lake_of: &[u32],
) -> Vec<[f32; 3]> {
    let number = lake_of[lake.last_cell];
    let middle = |cell: usize| {
        let (face, row, column) = places[cell];
        grid.sample_direction(face, row, column)
    };
    let inside = middle(lake.last_cell);
    bounding_lines(grid, places, &lake.cells, |cell| lake_of[cell] == number)
        .into_iter()
        .map(|sides| {
            let mut points: Vec<[f32; 3]> = sides
                .iter()
                .map(|&(cell, beyond)| {
                    shore_point(
                        middle(cell),
                        middle(beyond),
                        heights_m[cell],
                        heights_m[beyond],
                        lake.level_m,
                        lake_of[beyond] != NO_LAKE,
                    )
                    .as_vec3()
                    .to_array()
                })
                .collect();
            // Ground standing just at the level beyond two sides running one after the other
            // puts both sides' points at its middle.
            points.dedup();
            if points.len() > 1 && points.first() == points.last() {
                points.pop();
            }
            WaterBody {
                outline: points,
                water_elevation_m: f32::from(lake.level_m),
                outlet: None,
            }
        })
        .find(|body| body.contains(inside))
        .expect("one line runs round the outside of cells joined by their sides")
        .outline
}

/// The test planet's water off the sea, and where the water on each cell of the grid it was
/// routed on goes.
pub struct RoutedWater {
    pub water: Water,
    /// The `drains_to` field of that water.
    pub drains_to: Field,
}

/// The water of the test planet of a seed and a radius under a climate, for a ground on this
/// grid. Where the planet has no sea it has no water.
pub fn routed_water(
    seed: u32,
    radius_m: u32,
    climate: &Climate,
    ground_grid: CubeGrid,
) -> io::Result<RoutedWater> {
    let grid = CubeGrid::new(ground_grid.cells_per_side().min(ROUTING_CELLS_PER_SIDE));
    let places = cell_places(grid);
    let direction =
        |&(face, row, column): &(Face, u32, u32)| grid.sample_direction(face, row, column);
    let threads = thread_count();
    let heights_m: Vec<i16> = map_in_parallel(
        &places,
        threads,
        || (),
        |_, place| solid_elevation_m(direction(place), seed, grid),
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

    let mut drainage = drainage(grid, &places, &heights_m);
    let (lakes, lake_of) = lakes(grid, &places, &heights_m, &runoff_m3_per_s, &mut drainage);
    let flow_m3_per_s = flows_m3_per_s(&drainage, &runoff_m3_per_s);
    let Drainage {
        downstream,
        land_from_the_sea_up,
        ..
    } = &drainage;
    let land_from_the_tops_down = || land_from_the_sea_up.iter().rev().map(|&cell| cell as usize);
    let is_in_a_lake = |cell: usize| lake_of[cell] != NO_LAKE;
    let carries_a_river = |cell: usize| flow_m3_per_s[cell] >= MIN_RIVER_FLOW_M3_PER_S;
    let is_river =
        |cell: usize| downstream[cell] != NO_CELL && !is_in_a_lake(cell) && carries_a_river(cell);
    let is_sill = |cell: usize| {
        is_in_a_lake(cell)
            && lakes[lake_of[cell] as usize].last_cell == cell
            && carries_a_river(cell)
    };

    let mut bed_m: Vec<f32> = (0..heights_m.len())
        .map(|cell| match lake_of[cell] {
            NO_LAKE => f32::from(heights_m[cell].max(0)),
            lake => f32::from(lakes[lake as usize].level_m),
        })
        .collect();
    let mut rivers_in = vec![0u8; heights_m.len()];
    for cell in land_from_the_tops_down().filter(|&cell| is_river(cell) || is_sill(cell)) {
        let below = downstream[cell] as usize;
        if !is_in_a_lake(below) {
            bed_m[below] = bed_m[below].min(bed_m[cell]);
        }
        rivers_in[below] += 1;
    }

    let point = |cell: usize, flow_from: usize| ReachPoint {
        direction: direction(&places[cell]).as_vec3().to_array(),
        bed_elevation_m: bed_m[cell].min(bed_m[flow_from]),
        flow_m3_per_s: flow_m3_per_s[flow_from] as f32,
    };
    let starts_reach = |cell: usize| (is_river(cell) && rivers_in[cell] != 1) || is_sill(cell);
    let starts: Vec<usize> = (0..heights_m.len())
        .filter(|&cell| starts_reach(cell))
        .collect();
    let mut reach_of = vec![NO_CELL; heights_m.len()];
    for (reach, &start) in starts.iter().enumerate() {
        reach_of[start] = reach as u32;
    }
    let mut reaches = Vec::with_capacity(starts.len());
    for (reach, &start) in starts.iter().enumerate() {
        let mut points = vec![point(start, start)];
        let mut cell = start;
        let flows_into = loop {
            let below = downstream[cell] as usize;
            if is_in_a_lake(below) {
                points.push(point(below, cell));
                break Downstream::Body(lake_of[below]);
            }
            if !is_river(below) {
                points.push(point(below, cell));
                break Downstream::Nothing;
            }
            points.push(point(below, below));
            if starts_reach(below) {
                break Downstream::Reach(reach_of[below]);
            }
            reach_of[below] = reach as u32;
            cell = below;
        };
        reaches.push(Reach {
            points,
            downstream: flows_into,
        });
    }
    let bodies = lakes
        .iter()
        .map(|lake| WaterBody {
            outline: outline(grid, &places, &heights_m, lake, &lake_of),
            water_elevation_m: f32::from(lake.level_m),
            outlet: Some(reach_of[lake.last_cell]).filter(|_| is_sill(lake.last_cell)),
        })
        .collect();

    let reach_count = reaches.len() as u32;
    let mut goes_to: Vec<DrainsTo> = vec![DrainsTo::Sea; heights_m.len()];
    for &cell in land_from_the_sea_up {
        let cell = cell as usize;
        goes_to[cell] = if is_in_a_lake(cell) {
            DrainsTo::Body(lake_of[cell])
        } else if is_river(cell) {
            DrainsTo::Reach(reach_of[cell])
        } else {
            goes_to[downstream[cell] as usize]
        };
    }
    let stored = goes_to
        .into_iter()
        .map(|goes_to| drains_to::stored_number(Some(goes_to), reach_count));
    Ok(RoutedWater {
        water: Water { reaches, bodies },
        drains_to: Field::new(drains_to::description(grid), Values::U32(stored.collect()))?,
    })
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

    const CELLS_PER_SIDE: u32 = 64;

    fn routed(seed: u32) -> RoutedWater {
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let climate = Climate::new(seed, &Orbit::EARTH, grid).unwrap();
        routed_water(seed, RADIUS_M, &climate, grid).unwrap()
    }

    fn rivers_of(seed: u32) -> Water {
        routed(seed).water
    }

    /// The ground of seed 3 as the water was routed over it.
    fn routed_ground_m(point: &ReachPoint) -> i16 {
        solid_elevation_m(point_direction(point), 3, CubeGrid::new(CELLS_PER_SIDE))
    }

    /// Whether a reach is the one that leaves a body.
    fn leaves_a_body(water: &Water, reach: usize) -> bool {
        let mut outlets = water.bodies.iter().filter_map(|body| body.outlet);
        outlets.any(|outlet| outlet as usize == reach)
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
        for (number, reach) in rivers.reaches.iter().enumerate() {
            let (last, upstream) = reach.points.split_last().unwrap();
            let sill = usize::from(leaves_a_body(&rivers, number));
            for point in &upstream[sill..] {
                let ground_m = routed_ground_m(point);
                assert!(!is_under_sea(ground_m), "a river in the sea");
                assert!(point.bed_elevation_m <= f32::from(ground_m));
            }
            if reach.downstream == Downstream::Nothing {
                let ground_m = routed_ground_m(last);
                assert!(
                    is_under_sea(ground_m),
                    "a river ends on land at {ground_m} m"
                );
                assert_eq!(last.bed_elevation_m, 0.0);
            }
        }
    }

    #[test]
    fn a_lake_stands_as_high_as_its_rim_over_ground_that_lies_under_it() {
        let water = rivers_of(3);
        assert!(!water.bodies.is_empty(), "no lakes");
        let ground_m = |point: &ReachPoint| f32::from(routed_ground_m(point));
        let (mut flowed_into, mut left, mut rims_at_the_water) = (0, 0, 0);
        for reach in &water.reaches {
            if let Downstream::Body(body) = reach.downstream {
                flowed_into += 1;
                let last = reach.points.last().unwrap();
                assert!(ground_m(last) < water.bodies[body as usize].water_elevation_m);
            }
        }
        for body in &water.bodies {
            if let Some(outlet) = body.outlet {
                left += 1;
                let [sill, rim] = water.reaches[outlet as usize].points[..2] else {
                    panic!("a reach has two points");
                };
                assert_eq!(sill.bed_elevation_m, body.water_elevation_m);
                assert!(ground_m(&sill) < body.water_elevation_m);
                assert!(ground_m(&rim) <= body.water_elevation_m);
                rims_at_the_water += u32::from(ground_m(&rim) == body.water_elevation_m);
            }
        }
        assert!(flowed_into > 0 && left > 0, "{flowed_into} in, {left} out");
        assert!(
            rims_at_the_water > 0,
            "no lake leaves over a rim as high as it"
        );
    }

    #[test]
    fn each_cell_drains_to_the_reach_that_runs_through_it_or_the_lake_it_lies_in() {
        let RoutedWater { water, drains_to } = routed(3);
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let reach_count = water.reaches.len() as u32;
        let goes_to = |direction: DVec3| {
            let (face, row, column) = grid.sample_containing(direction);
            let stored = drains_to
                .values()
                .stored_number(grid.sample_index(face, row, column));
            drains_to::drains_to(stored as u32, reach_count)
        };
        for (number, reach) in water.reaches.iter().enumerate() {
            let (last, upstream) = reach.points.split_last().unwrap();
            let sill = usize::from(leaves_a_body(&water, number));
            for point in &upstream[sill..] {
                let here = goes_to(point_direction(point));
                assert_eq!(here, Some(DrainsTo::Reach(number as u32)));
            }
            let at_the_end = match reach.downstream {
                Downstream::Nothing => DrainsTo::Sea,
                Downstream::Reach(downstream) => DrainsTo::Reach(downstream),
                Downstream::Body(body) => DrainsTo::Body(body),
            };
            assert_eq!(goes_to(point_direction(last)), Some(at_the_end));
        }
        let cells = grid.sample_count();
        let known = (0..cells).filter(|&cell| {
            drains_to.values().stored_number(cell) != f64::from(drains_to::NO_DATA)
        });
        assert_eq!(known.count(), cells);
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
    fn every_lake_is_fed_a_rivers_worth_of_water_and_a_river_leaves_it() {
        let water = rivers_of(3);
        assert!(!water.bodies.is_empty(), "no lakes");
        for body in &water.bodies {
            let outlet = body.outlet.expect("an unfed lake");
            let leaving = water.reaches[outlet as usize].points[0].flow_m3_per_s;
            assert!(f64::from(leaving) >= MIN_RIVER_FLOW_M3_PER_S);
        }
    }

    #[test]
    fn a_rivers_bed_never_rises_along_it_nor_where_it_joins_another() {
        let rivers = rivers_of(3);
        for reach in &rivers.reaches {
            let beds: Vec<f32> = reach
                .points
                .iter()
                .map(|point| point.bed_elevation_m)
                .collect();
            assert!(beds.windows(2).all(|pair| pair[0] >= pair[1]), "{beds:?}");
            if let Downstream::Reach(downstream) = reach.downstream {
                let joined_at = rivers.reaches[downstream as usize].points[0].bed_elevation_m;
                assert!(beds[beds.len() - 1] >= joined_at);
            }
        }
    }

    #[test]
    fn every_river_runs_on_through_its_lakes_to_the_sea() {
        let water = rivers_of(3);
        let mut through_a_lake = 0;
        for first in 0..water.reaches.len() {
            let mut reach = &water.reaches[first];
            for _ in 0..=water.reaches.len() {
                match reach.downstream {
                    Downstream::Nothing => break,
                    Downstream::Reach(next) => reach = &water.reaches[next as usize],
                    Downstream::Body(body) => {
                        through_a_lake += 1;
                        let outlet = water.bodies[body as usize]
                            .outlet
                            .expect("a lake a river runs into has a river leaving it");
                        reach = &water.reaches[outlet as usize];
                    }
                }
            }
            assert_eq!(reach.downstream, Downstream::Nothing, "a ring of rivers");
            let mouth = routed_ground_m(reach.points.last().unwrap());
            assert!(is_under_sea(mouth), "a river ends on land at {mouth} m");
        }
        assert!(through_a_lake > 0, "no river runs through a lake");
    }

    /// Metres the ground rises a cell away from the bottom of a cone.
    const CONE_RISE_M: f64 = 100.0;

    #[test]
    fn a_lakes_outline_runs_along_the_grounds_contour_at_its_level_and_round_its_cells() {
        let grid = CubeGrid::new(32);
        let places = cell_places(grid);
        let bottom = grid.sample_index(Face::PlusX, 16, 16);
        let middle = |cell: usize| {
            let (face, row, column) = places[cell];
            grid.sample_direction(face, row, column)
        };
        let cell_angle_rad = std::f64::consts::FRAC_PI_2 / f64::from(grid.cells_per_side());
        let cone_m = |direction: DVec3| {
            direction.angle_between(middle(bottom)) / cell_angle_rad * CONE_RISE_M
        };
        let heights_m: Vec<i16> = (0..places.len())
            .map(|cell| cone_m(middle(cell)).round() as i16)
            .collect();
        let level_m: i16 = 450;
        let mut cells = vec![bottom];
        let mut unspread = vec![bottom];
        while let Some(cell) = unspread.pop() {
            for side in cell_sides(grid, places[cell]) {
                if heights_m[side.neighbour] < level_m && !cells.contains(&side.neighbour) {
                    cells.push(side.neighbour);
                    unspread.push(side.neighbour);
                }
            }
        }
        let mut lake_of = vec![NO_LAKE; places.len()];
        cells.iter().for_each(|&cell| lake_of[cell] = 0);
        let lake = Lake {
            last_cell: bottom,
            level_m,
            cells,
        };

        let body = WaterBody {
            outline: outline(grid, &places, &heights_m, &lake, &lake_of),
            water_elevation_m: f32::from(level_m),
            outlet: None,
        };
        for point in &body.outline {
            let off_m = cone_m(DVec3::from(point.map(f64::from))) - f64::from(level_m);
            assert!(off_m.abs() < CONE_RISE_M / 4.0, "{off_m} m off the contour");
        }
        assert!(lake.cells.iter().all(|&cell| body.contains(middle(cell))));
        Water {
            reaches: Vec::new(),
            bodies: vec![body],
        }
        .validate()
        .unwrap();
    }

    #[test]
    fn a_cell_touches_eight_others_or_seven_at_a_corner_of_the_cube() {
        let grid = CubeGrid::new(4);
        assert_eq!(neighbours(grid, (Face::PlusX, 1, 1)).len(), 8);
        assert_eq!(neighbours(grid, (Face::PlusX, 0, 2)).len(), 8);
        assert_eq!(neighbours(grid, (Face::PlusX, 0, 0)).len(), 7);
    }
}
