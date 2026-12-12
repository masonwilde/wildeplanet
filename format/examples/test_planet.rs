//! Writes the test planet (`wildeplanet_format::test_planet`) as a `.wp` file: noisy ground over
//! a sea at nought, the same strata under every sample, less the soil under the sea, and a
//! biome and a root depth for the land. It is written a block at a time, so a grid fits in
//! memory however wide, up to the blocks a file's directory lists (`GroundLayout::new` says
//! how many).
//!
//! `--name <name>` the planet's name and its file's, `test` unless said.
//! `--seed <n>` what the ground's noise reads, 1 unless said.
//! `--radius-km <km>` the planet's radius, 6371 unless said.
//! `--radius-m <m>` the same in metres, for a radius that is no whole number of kilometres.
//! `--cells <n>` cells a face side, 128 unless said.
//! `--out <dir>` where the file goes, `.tmp/planets` unless said.

use std::fs;
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::time::Instant;

use wildeplanet_format::cube::CubeGrid;
use wildeplanet_format::ground::GroundReader;
use wildeplanet_format::planet::PlanetReader;
use wildeplanet_format::test_planet;

const METRES_PER_KM: u32 = 1_000;

fn main() -> std::io::Result<()> {
    let (mut name, mut seed, mut radius_m, mut cells, mut out) = (
        "test".to_owned(),
        1u32,
        6_371 * METRES_PER_KM,
        128u32,
        PathBuf::from(".tmp/planets"),
    );
    let mut args = std::env::args().skip(1);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} wants a value"));
        match flag.as_str() {
            "--name" => name = value,
            "--seed" => seed = value.parse().expect("--seed wants a whole number"),
            "--radius-km" => {
                radius_m = value
                    .parse::<u32>()
                    .expect("--radius-km wants a whole number")
                    * METRES_PER_KM
            }
            "--radius-m" => radius_m = value.parse().expect("--radius-m wants a whole number"),
            "--cells" => cells = value.parse().expect("--cells wants a whole number"),
            "--out" => out = PathBuf::from(value),
            other => panic!("no flag {other}"),
        }
    }
    fs::create_dir_all(&out)?;
    let path = out.join(format!("{name}.wp"));
    let grid = CubeGrid::new(cells);
    let began = Instant::now();
    test_planet::write(
        &name,
        seed,
        radius_m,
        grid,
        BufWriter::new(fs::File::create(&path)?),
    )?;
    println!(
        "{}: {} columns, {} bytes, written in {:.1} s",
        path.display(),
        grid.sample_count(),
        fs::metadata(&path)?.len(),
        began.elapsed().as_secs_f64()
    );
    for section in PlanetReader::open(BufReader::new(fs::File::open(&path)?))?.entries() {
        println!(
            "  {}: {} bytes, {} inflated",
            section.name, section.deflated_len, section.inflated_len
        );
    }
    let ground = GroundReader::open(fs::File::open(&path)?)?;
    let layout = ground.layout();
    println!(
        "  {} blocks of {} cells a side, bands from {:?} m",
        layout.blocks.block_count(),
        layout.blocks.block_side,
        layout.band_tops_m
    );
    for (piece, sizes) in ground.piece_sizes().into_iter().enumerate() {
        let name = if piece == 0 {
            "surface".to_owned()
        } else {
            format!("band {}", piece - 1)
        };
        println!(
            "  {name}: {} bytes, {} inflated",
            sizes.deflated_bytes, sizes.inflated_bytes
        );
    }
    Ok(())
}
