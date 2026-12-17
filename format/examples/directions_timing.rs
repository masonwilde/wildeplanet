//! Times working out the directions of a tile's face coordinates, the way a game crate calling
//! this one does: [`CubeGrid::directions_at`] over the whole tile, and [`CubeGrid::direction_at`]
//! point by point beside it. Prints each one's median time a tile over many rounds.

use std::hint::black_box;
use std::time::Instant;

use clap::Parser;
use wildeplanet_format::cube::{CubeGrid, Face};

/// Times a tile's directions, batched and point by point.
#[derive(Parser)]
struct Args {
    /// Cells a face side.
    #[arg(long, default_value_t = 16_384)]
    cells: u32,
    /// Face coordinates a tile side.
    #[arg(long, default_value_t = 68)]
    tile_side: u32,
    /// Tiles in one timed round, spread over the six faces.
    #[arg(long, default_value_t = 600)]
    tiles_per_round: u32,
    /// Timed rounds, whose median is printed.
    #[arg(long, default_value_t = 21)]
    rounds: usize,
}

/// Where a sample stands across its cell.
const CELL_MIDDLE: f64 = 0.5;

/// Primes each tile's number is multiplied by to find its first column and its first row, so
/// the tiles are spread over the face rather than marching along one line.
const COLUMN_SPREAD: u32 = 7_919;
const ROW_SPREAD: u32 = 6_007;

/// How far the y and z bits are turned before they are folded into the sum, so a direction's
/// components swapped round sum differently.
const Y_BITS_TURN: u32 = 21;
const Z_BITS_TURN: u32 = 42;

/// A tile's coordinates along one axis, a cell apart from its first, through cell middles.
fn tile_coordinates(first_cell: u32, tile_side: u32) -> Vec<f64> {
    (0..tile_side)
        .map(|step| f64::from(first_cell + step) + CELL_MIDDLE)
        .collect()
}

/// Every tile of a round: its face and its first cell along each axis, spread over the face.
fn round_tiles(args: &Args) -> Vec<(Face, Vec<f64>, Vec<f64>)> {
    let free_cells = args.cells.saturating_sub(args.tile_side).max(1);
    (0..args.tiles_per_round)
        .map(|tile| {
            let face = Face::ALL[tile as usize % Face::ALL.len()];
            let first_u = tile.wrapping_mul(COLUMN_SPREAD) % free_cells;
            let first_v = tile.wrapping_mul(ROW_SPREAD) % free_cells;
            (
                face,
                tile_coordinates(first_u, args.tile_side),
                tile_coordinates(first_v, args.tile_side),
            )
        })
        .collect()
}

/// A sum of every direction's bits, so no direction can go unworked.
fn bits_sum(directions: impl Iterator<Item = glam::DVec3>) -> u64 {
    directions.fold(0, |sum, d| {
        sum.wrapping_add(
            d.x.to_bits()
                ^ d.y.to_bits().rotate_left(Y_BITS_TURN)
                ^ d.z.to_bits().rotate_left(Z_BITS_TURN),
        )
    })
}

/// The median over the rounds of nanoseconds a tile, and every round's bits sum, which must
/// all agree.
fn median_ns_per_tile(
    args: &Args,
    tiles: &[(Face, Vec<f64>, Vec<f64>)],
    tile_bits: impl Fn(Face, &[f64], &[f64]) -> u64,
) -> (f64, u64) {
    let mut times_ns = Vec::with_capacity(args.rounds);
    let mut round_sum = 0;
    for _ in 0..args.rounds {
        let start = Instant::now();
        round_sum = tiles.iter().fold(0u64, |sum, (face, us, vs)| {
            sum.wrapping_add(tile_bits(*face, black_box(us), black_box(vs)))
        });
        black_box(round_sum);
        times_ns.push(start.elapsed().as_nanos() as f64 / tiles.len() as f64);
    }
    times_ns.sort_by(f64::total_cmp);
    (times_ns[times_ns.len() / 2], round_sum)
}

fn main() {
    let args = Args::parse();
    let grid = CubeGrid::new(args.cells);
    let tiles = round_tiles(&args);
    let (batched_ns, batched_sum) = median_ns_per_tile(&args, &tiles, |face, us, vs| {
        bits_sum(grid.directions_at(face, us, vs))
    });
    let (scalar_ns, scalar_sum) = median_ns_per_tile(&args, &tiles, |face, us, vs| {
        bits_sum(
            vs.iter()
                .flat_map(|&v| us.iter().map(move |&u| grid.direction_at(face, u, v))),
        )
    });
    assert_eq!(
        batched_sum, scalar_sum,
        "the batched directions are the scalar ones"
    );
    println!(
        "{0} x {0} tiles on a grid of {1} a side, median of {2} rounds of {3} tiles",
        args.tile_side, args.cells, args.rounds, args.tiles_per_round
    );
    println!("directions_at {:>10.0} ns a tile", batched_ns);
    println!("direction_at  {:>10.0} ns a tile", scalar_ns);
}
