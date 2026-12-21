//! Writes a page to look at a planet on: its ground raised on a globe that is spun and zoomed
//! with the mouse, coloured by its height or by one of the layers its columns and fields give.
//! The page is one file with everything in it and opens from disk.
//!
//! It reads the planet a block at a time and holds only the columns and values it draws, so
//! a planet of any width is shown.

mod globe;
mod layer;
mod page;

use std::fs;
use std::io::{self, BufReader};
use std::path::PathBuf;

use clap::Parser;
use wildeplanet_format::field::{Field, FieldReader};
use wildeplanet_format::landforms::Landforms;
use wildeplanet_format::planet::{PlanetReader, SectionKind};
use wildeplanet_format::planet_ground::PlanetGround;
use wildeplanet_format::point_landforms::PointLandforms;

use wildeplanet_format::water::Water;

use crate::globe::Globe;

/// Writes a page showing a planet as a globe to spin and zoom.
#[derive(Parser)]
struct Args {
    /// The planet file to show.
    planet: PathBuf,
    /// Where the page goes, the planet's path with `.html` unless said.
    #[arg(long)]
    out: Option<PathBuf>,
    /// Cells a face side the globe is drawn with, never more than the planet has.
    #[arg(long, default_value_t = 512)]
    cells: u32,
}

/// Every field a planet file holds, each sampled no wider than `cells_per_side`, its water,
/// its landforms and its point landforms, none of them for a file with none.
fn fields_water_and_landforms(
    path: &PathBuf,
    cells_per_side: u32,
) -> io::Result<(Vec<Field>, Water, Landforms, PointLandforms)> {
    let mut planet = PlanetReader::open(BufReader::new(fs::File::open(path)?))?;
    let names: Vec<String> = planet
        .entries()
        .iter()
        .filter(|entry| entry.kind == SectionKind::Field)
        .map(|entry| entry.name.clone())
        .collect();
    let file = fs::File::open(path)?;
    let mut fields = Vec::with_capacity(names.len());
    for name in names {
        if let Some(field) = FieldReader::open(&file, &name)? {
            fields.push(field.read_sampled(cells_per_side)?);
        }
    }
    let water = planet.water()?.unwrap_or_default();
    let landforms = planet.landforms()?.unwrap_or_default();
    let point_landforms = planet.point_landforms()?.unwrap_or_default();
    Ok((fields, water, landforms, point_landforms))
}

fn main() -> io::Result<()> {
    let args = Args::parse();
    let out = args
        .out
        .unwrap_or_else(|| args.planet.with_extension("html"));
    let ground = PlanetGround::read_sampled(fs::File::open(&args.planet)?, args.cells)?;
    let (fields, water, landforms, point_landforms) =
        fields_water_and_landforms(&args.planet, args.cells)?;
    let globe = Globe::new(&ground, &fields, args.cells)
        .with_water(&water)
        .with_landforms(&landforms)
        .with_point_landforms(&point_landforms);
    let page = page::page(&ground.header, &globe)?;
    fs::write(&out, &page)?;
    println!(
        "{}: {} cells a face, {} layers, {} bytes",
        out.display(),
        globe.grid.cells_per_side(),
        globe.layers.len(),
        page.len()
    );
    Ok(())
}
