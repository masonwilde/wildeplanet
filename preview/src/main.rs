//! Writes a page to look at a planet on: its ground raised on a globe that is spun and zoomed
//! with the mouse, coloured by its height or by one of the layers its columns and fields give.
//! The page is one file with everything in it and opens from disk.
//!
//! It holds the planet's whole ground, so it is for planets up to about 1,024 cells a face.

mod globe;
mod layer;
mod page;

use std::fs;
use std::io::{self, BufReader};
use std::path::PathBuf;

use clap::Parser;
use wildeplanet_format::field::Field;
use wildeplanet_format::planet::{PlanetReader, SectionKind};
use wildeplanet_format::planet_ground::PlanetGround;

use wildeplanet_format::watercourses::Watercourses;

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

/// Every field a planet file holds, and its watercourses, none of them for a file with none.
fn fields_and_watercourses(path: &PathBuf) -> io::Result<(Vec<Field>, Watercourses)> {
    let mut planet = PlanetReader::open(BufReader::new(fs::File::open(path)?))?;
    let names: Vec<String> = planet
        .entries()
        .iter()
        .filter(|entry| entry.kind == SectionKind::Field)
        .map(|entry| entry.name.clone())
        .collect();
    let mut fields = Vec::with_capacity(names.len());
    for name in names {
        fields.extend(planet.read_field(&name)?);
    }
    Ok((fields, planet.watercourses()?.unwrap_or_default()))
}

fn main() -> io::Result<()> {
    let args = Args::parse();
    let out = args
        .out
        .unwrap_or_else(|| args.planet.with_extension("html"));
    let ground = PlanetGround::read(BufReader::new(fs::File::open(&args.planet)?))?;
    let (fields, watercourses) = fields_and_watercourses(&args.planet)?;
    let globe = Globe::new(&ground, &fields, args.cells).with_watercourses(&watercourses);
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
