//! Writes the test planet (`wildeplanet_format::test_planet`) as a `.wp` file: noisy ground over
//! a sea at nought, the same beds under every sample, worn, bent and strained as the ground's
//! shape says, with a soil on the land, under an orbit, with the climate the two give and the biome and root depth it grows on the land. It
//! is written a block at a time, so a grid fits in memory however wide, up to the blocks a
//! file's directory lists (`GroundLayout::new` says how many).

use std::fs;
use std::io::{BufReader, BufWriter};
use std::path::PathBuf;
use std::time::Instant;

use clap::Parser;
use wildeplanet_format::cube::CubeGrid;
use wildeplanet_format::ground::GroundReader;
use wildeplanet_format::orbit::Orbit;
use wildeplanet_format::planet::PlanetReader;
use wildeplanet_format::test_planet;

const METRES_PER_KM: u32 = 1_000;
const SECONDS_PER_HOUR: f64 = 3_600.0;
const SECONDS_PER_DAY: f64 = 86_400.0;
/// The radius whose cube face is 2^19 m across along the ground, 2^20 / π metres.
const DEFAULT_RADIUS_M: u32 = 333_772;

/// Writes the test planet as a `.wp` file.
#[derive(Parser)]
struct Args {
    /// The planet's name and its file's.
    #[arg(long, default_value = "test")]
    name: String,
    /// What the ground's noise reads.
    #[arg(long, default_value_t = 1)]
    seed: u32,
    /// The planet's radius in kilometres. Unless this or --radius-m is said, 333,772 m, a face
    /// 2^19 m across.
    #[arg(long, conflicts_with = "radius_m")]
    radius_km: Option<u32>,
    /// The radius in metres, for one that is no whole number of kilometres.
    #[arg(long)]
    radius_m: Option<u32>,
    /// Cells a face side. At the radius unless said, a cell 32 m across.
    #[arg(long, default_value_t = 16_384)]
    cells: u32,
    /// The directory the file goes in.
    #[arg(long, default_value = ".tmp/planets")]
    out: PathBuf,
    /// How far the planet's axis leans in degrees, Earth's 23.44 unless said.
    #[arg(long)]
    tilt_deg: Option<f64>,
    /// Noon to noon in hours, 24 unless said.
    #[arg(long)]
    day_hours: Option<f64>,
    /// Once round the star in days of 24 hours, 365.25 unless said.
    #[arg(long)]
    year_days: Option<f64>,
}

fn main() -> std::io::Result<()> {
    let args = Args::parse();
    let mut orbit = Orbit::EARTH;
    if let Some(tilt_deg) = args.tilt_deg {
        orbit.axial_tilt_rad = tilt_deg.to_radians();
    }
    if let Some(day_hours) = args.day_hours {
        orbit.day_s = day_hours * SECONDS_PER_HOUR;
    }
    if let Some(year_days) = args.year_days {
        orbit.year_s = year_days * SECONDS_PER_DAY;
    }
    let radius_m = args.radius_m.unwrap_or_else(|| {
        args.radius_km
            .map_or(DEFAULT_RADIUS_M, |radius_km| radius_km * METRES_PER_KM)
    });
    let (name, seed, cells, out) = (args.name, args.seed, args.cells, args.out);
    fs::create_dir_all(&out)?;
    let path = out.join(format!("{name}.wp"));
    let grid = CubeGrid::new(cells);
    let began = Instant::now();
    test_planet::write(
        &name,
        seed,
        radius_m,
        grid,
        &orbit,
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
