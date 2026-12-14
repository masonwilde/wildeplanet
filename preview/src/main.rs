//! Writes a page to look at a planet on: its ground raised on a globe that is spun and zoomed
//! with the mouse, coloured by its height or by one of the layers its columns and fields give.
//! The page is one file with everything in it and opens from disk.
//!
//! It holds the planet's whole ground, so it is for planets up to about 1,024 cells a face.
//!
//! `globe_page <planet.wp> --out <page.html> [--cells <n>]`
//!
//! `--out <page.html>` where the page goes, the planet's path with `.html` unless said.
//! `--cells <n>` cells a face side the globe is drawn with, 512 unless said, and never more
//! than the planet has.

mod globe;
mod layer;
mod page;

use std::fs;
use std::io::{self, BufReader};
use std::path::PathBuf;

use wildeplanet_format::field::Field;
use wildeplanet_format::planet::{PlanetReader, SectionKind};
use wildeplanet_format::planet_ground::PlanetGround;

use crate::globe::Globe;

const DEFAULT_CELLS_PER_SIDE: u32 = 512;

fn fields(path: &PathBuf) -> io::Result<Vec<Field>> {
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
    Ok(fields)
}

fn main() -> io::Result<()> {
    let mut args = std::env::args().skip(1);
    let planet_path = PathBuf::from(args.next().expect("globe_page wants a planet file"));
    let (mut out, mut cells_per_side) =
        (planet_path.with_extension("html"), DEFAULT_CELLS_PER_SIDE);
    while let Some(flag) = args.next() {
        let value = args
            .next()
            .unwrap_or_else(|| panic!("{flag} wants a value"));
        match flag.as_str() {
            "--out" => out = PathBuf::from(value),
            "--cells" => cells_per_side = value.parse().expect("--cells wants a whole number"),
            other => panic!("no flag {other}"),
        }
    }
    let ground = PlanetGround::read(BufReader::new(fs::File::open(&planet_path)?))?;
    let globe = Globe::new(&ground, &fields(&planet_path)?, cells_per_side);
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
