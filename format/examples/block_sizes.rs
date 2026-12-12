//! Measures what cutting a planet's ground into blocks of each side costs: the planet is
//! written again with blocks of that side, in memory, and the bytes its surfaces and its bands
//! take and the time one block takes to read down to each depth are printed.
//!
//! `block_sizes <planet.wp> [--first-band-depth-m <m>] [--sides <n,n,...>]`
//!
//! The ground is cut into two bands at the first band's depth, `DEFAULT_FIRST_BAND_DEPTH_M`
//! unless said. The sides are every power of two from 8 up to the face's side or
//! `MAX_BLOCK_SIDE` unless said.

use std::fs;
use std::io::BufReader;
use std::time::Instant;

use wildeplanet_format::blocks::MAX_BLOCK_SIDE;
use wildeplanet_format::ground::{DEFAULT_FIRST_BAND_DEPTH_M, Depth, GroundLayout, GroundReader};
use wildeplanet_format::planet_ground::PlanetGround;

const USAGE: &str = "block_sizes <planet.wp> [--first-band-depth-m <m>] [--sides <n,n,...>]";
const MIN_SIDE: u32 = 8;
const MS_PER_S: f64 = 1_000.0;

/// How many milliseconds reading a block down to a depth takes, averaged over every block.
fn read_ms_per_block(reader: &GroundReader<Vec<u8>>, depth: Depth) -> std::io::Result<f64> {
    let began = Instant::now();
    for block in reader.layout().blocks.block_ids() {
        reader.read_block(block, depth)?;
    }
    Ok(MS_PER_S * began.elapsed().as_secs_f64() / reader.layout().blocks.block_count() as f64)
}

fn main() -> std::io::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect(USAGE);
    let (mut first_band_depth_m, mut sides) = (DEFAULT_FIRST_BAND_DEPTH_M, Vec::new());
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} wants a value"));
        match flag.as_str() {
            "--first-band-depth-m" => {
                first_band_depth_m = value.parse().expect("--first-band-depth-m wants metres")
            }
            "--sides" => {
                sides = value
                    .split(',')
                    .map(|side| side.parse().expect("--sides wants whole numbers"))
                    .collect()
            }
            other => panic!("no flag {other}"),
        }
    }
    let mut ground = PlanetGround::read(BufReader::new(fs::File::open(&path)?))?;
    let cells_per_side = ground.grid().cells_per_side();
    if sides.is_empty() {
        let largest = cells_per_side.min(MAX_BLOCK_SIDE);
        sides = (MIN_SIDE.trailing_zeros()..=largest.trailing_zeros())
            .map(|power| 1 << power)
            .filter(|side| cells_per_side % side == 0)
            .collect();
    }
    let cells = ground.grid().sample_count();
    println!(
        "{path}: {cells_per_side} a face, {cells} cells, {} strata, first band down to {first_band_depth_m} m",
        ground.columns().strata_len()
    );
    println!(
        "side blocks | deflated bytes: surface first-band last-band file | a cell | inflated a block: first-band last-band | read a block ms: surface first-band full"
    );

    for side in sides {
        let layout = GroundLayout {
            band_tops_m: vec![first_band_depth_m],
            ..ground.layout().clone().with_block_side(side)
        };
        ground = ground.with_layout(layout)?;
        let mut file = Vec::new();
        ground.write(&mut file)?;
        let file_bytes = file.len();
        let reader = GroundReader::open(file)?;
        let block_count = reader.layout().blocks.block_count();
        let [surface, first_band, last_band] = reader.piece_sizes()[..] else {
            unreachable!("two bands and a surface")
        };
        println!(
            "{side:>4} {block_count:>7} | {:>11} {:>11} {:>11} {file_bytes:>11} | {:>6.3} | {:>9} {:>9} | {:>7.4} {:>7.4} {:>7.4}",
            surface.deflated_bytes,
            first_band.deflated_bytes,
            last_band.deflated_bytes,
            file_bytes as f64 / cells as f64,
            first_band.inflated_bytes / block_count as u64,
            last_band.inflated_bytes / block_count as u64,
            read_ms_per_block(&reader, Depth::Surface)?,
            read_ms_per_block(&reader, Depth::DownToM(first_band_depth_m))?,
            read_ms_per_block(&reader, Depth::Full)?,
        );
    }
    Ok(())
}
