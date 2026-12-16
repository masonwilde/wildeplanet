//! Times what writing the test planet is made of, each alone and into nothing, so no disk is in
//! the times: working out every cell's elevation, a field of one value (what cutting, deflating
//! and listing blocks costs with nothing to work out), the same field with every elevation
//! worked out and thrown away (what the writer's batches add to the elevations), the climate
//! under Earth's orbit, the biome field, the root depth field, and the whole file.

use std::io;
use std::time::Instant;

use clap::Parser;
use wildeplanet_format::biome;
use wildeplanet_format::blocks::{BlockId, BlockLayout};
use wildeplanet_format::cube::CubeGrid;
use wildeplanet_format::field::{FieldDescription, StoredType, Values};
use wildeplanet_format::orbit::Orbit;
use wildeplanet_format::planet::{Header, PlanetWriter};
use wildeplanet_format::root_depth;
use wildeplanet_format::test_planet;
use wildeplanet_format::test_planet::climate::Climate;

const NAME: &str = "test";

/// Times what writing the test planet is made of, each alone and into nothing.
#[derive(Parser)]
struct Args {
    /// What the ground's noise reads.
    #[arg(long, default_value_t = 1)]
    seed: u32,
    /// The planet's radius in metres.
    #[arg(long, default_value_t = 166_886)]
    radius_m: u32,
    /// Cells a face side.
    #[arg(long, default_value_t = 8_192)]
    cells: u32,
}

fn block_solid_elevations_m(
    block_layout: BlockLayout,
    block: BlockId,
    seed: u32,
) -> impl Iterator<Item = i16> {
    block_layout.block_cells(block).map(move |(row, column)| {
        let direction = block_layout.grid.sample_direction(block.face, row, column);
        test_planet::solid_elevation_m(direction, seed, block_layout.grid)
    })
}

/// How long working out every cell's elevation takes across every core, in seconds, and the
/// elevations' sum, so the work cannot be dropped.
fn time_elevations(block_layout: BlockLayout, seed: u32) -> (f64, i64) {
    let block_ids: Vec<BlockId> = block_layout.block_ids().collect();
    let threads = std::thread::available_parallelism().map_or(1, |cores| cores.get());
    let began = Instant::now();
    let sum_m = std::thread::scope(|scope| {
        let shares: Vec<_> = block_ids
            .chunks(block_ids.len().div_ceil(threads))
            .map(|share| {
                scope.spawn(move || {
                    share
                        .iter()
                        .flat_map(|&block| block_solid_elevations_m(block_layout, block, seed))
                        .map(i64::from)
                        .sum::<i64>()
                })
            })
            .collect();
        shares
            .into_iter()
            .map(|share| share.join().expect("a share of the elevations panicked"))
            .sum()
    });
    (began.elapsed().as_secs_f64(), sum_m)
}

/// How long writing one field into nothing takes, in seconds.
fn time_field(
    header: &Header,
    description: FieldDescription,
    block_values: impl Fn(BlockId) -> Values + Sync,
) -> io::Result<f64> {
    let began = Instant::now();
    let mut writer = PlanetWriter::begin(io::sink(), header)?;
    let mut field_writer = writer.begin_field(description)?;
    field_writer.write_every_block(|block| Ok(block_values(block)))?;
    field_writer.finish()?;
    writer.finish()?;
    Ok(began.elapsed().as_secs_f64())
}

fn main() -> io::Result<()> {
    let Args {
        seed,
        radius_m,
        cells,
    } = Args::parse();
    let grid = CubeGrid::new(cells);
    let block_layout = BlockLayout::new(grid);
    let header = Header {
        name: NAME.to_owned(),
        seed,
        radius_m,
    };
    println!(
        "{} cells in {} blocks",
        grid.sample_count(),
        block_layout.block_count()
    );

    let (elevations_s, sum_m) = time_elevations(block_layout, seed);
    println!("elevations alone: {elevations_s:.2} s (sum {sum_m} m)");

    let one_value = FieldDescription::plain("one value", grid, StoredType::U8);
    let cells_per_block = block_layout.cells_per_block();
    let one_value_s = time_field(&header, one_value, |_| Values::U8(vec![0; cells_per_block]))?;
    println!("a field of one value: {one_value_s:.2} s");

    let one_value = FieldDescription::plain("one value", grid, StoredType::U8);
    let one_value_with_elevations_s = time_field(&header, one_value, |block| {
        let sum_m: i64 = block_solid_elevations_m(block_layout, block, seed)
            .map(i64::from)
            .sum();
        std::hint::black_box(sum_m);
        Values::U8(vec![0; cells_per_block])
    })?;
    println!("a field of one value, the elevations worked out: {one_value_with_elevations_s:.2} s");

    let began = Instant::now();
    let climate = Climate::new(seed, &Orbit::EARTH, grid)?;
    println!("the climate: {:.2} s", began.elapsed().as_secs_f64());

    let block_vegetation = |block: BlockId| {
        block_layout.block_cells(block).map(move |(row, column)| {
            let direction = grid.sample_direction(block.face, row, column);
            (
                direction,
                test_planet::solid_elevation_m(direction, seed, grid),
            )
        })
    };
    let climate = &climate;
    let biome_s = time_field(&header, biome::description(grid), |block| {
        Values::U8(
            block_vegetation(block)
                .map(|(direction, solid_m)| {
                    let grown = climate.vegetation(direction, solid_m);
                    biome::stored_number(grown.map(|grown| grown.biome))
                })
                .collect(),
        )
    })?;
    println!("the biome field: {biome_s:.2} s");

    let root_depth_s = time_field(&header, root_depth::description(grid), |block| {
        Values::U16(
            block_vegetation(block)
                .map(|(direction, solid_m)| {
                    let grown = climate.vegetation(direction, solid_m);
                    root_depth::stored_number(grown.map(|grown| grown.root_depth_m))
                })
                .collect(),
        )
    })?;
    println!("the root depth field: {root_depth_s:.2} s");

    let began = Instant::now();
    test_planet::write(NAME, seed, radius_m, grid, &Orbit::EARTH, io::sink())?;
    println!("the whole file: {:.2} s", began.elapsed().as_secs_f64());
    Ok(())
}
