//! Prints what reading a planet's water by place costs, for reading by eye: how large
//! the section is, how long its index takes to open, how many reaches the tiles list, and how
//! long the curves near the busiest tile and the whole section take to read.

use std::fs::File;
use std::io::{self, BufReader};
use std::path::PathBuf;
use std::time::Instant;

use clap::Parser;
use wildeplanet_format::cube::Face;
use wildeplanet_format::planet::PlanetReader;
use wildeplanet_format::water::{SECTION_NAME, WaterReader};

/// Prints what reading a planet's water by place costs.
#[derive(Parser)]
struct Args {
    /// The planet file to read.
    planet: PathBuf,
}

fn main() -> io::Result<()> {
    let path = Args::parse().planet;
    let mut planet = PlanetReader::open(BufReader::new(File::open(&path)?))?;
    let Some(entry) = planet.entry(SECTION_NAME) else {
        println!("no water");
        return Ok(());
    };
    println!(
        "section: {} bytes deflated, {} inflated",
        entry.deflated_len, entry.inflated_len
    );

    let started = Instant::now();
    let reader = WaterReader::open(File::open(&path)?)?.expect("the section is there");
    let opened_in = started.elapsed();
    let grid = reader.index_grid();
    let side = grid.cells_per_side();
    let tiles = Face::ALL.into_iter().flat_map(|face| {
        (0..side).flat_map(move |row| (0..side).map(move |column| (face, row, column)))
    });
    let (mut tiles_with_reaches, mut listed) = (0usize, 0usize);
    let mut busiest = (Face::ALL[0], 0, 0);
    for (face, row, column) in tiles {
        let near = reader.reaches_near(face, row, column).len();
        tiles_with_reaches += usize::from(near > 0);
        listed += near;
        let (busiest_face, busiest_row, busiest_column) = busiest;
        if near
            > reader
                .reaches_near(busiest_face, busiest_row, busiest_column)
                .len()
        {
            busiest = (face, row, column);
        }
    }
    println!(
        "index: {side} tiles a face side, opened in {opened_in:.1?}, {} reaches, {tiles_with_reaches} of {} tiles list any, {listed} listings in all",
        reader.reach_count(),
        grid.sample_count(),
    );

    let tiles = Face::ALL.into_iter().flat_map(|face| {
        (0..side).flat_map(move |row| (0..side).map(move |column| (face, row, column)))
    });
    let body_listings: Vec<usize> = tiles
        .map(|(face, row, column)| reader.bodies_near(face, row, column).len())
        .collect();
    let every_body: Vec<u32> = (0..reader.body_count()).collect();
    let started = Instant::now();
    let bodies = reader.bodies(&every_body)?;
    println!(
        "bodies: {} of {} corners read in {:.1?}, {} tiles list any, {} listings in all",
        bodies.len(),
        bodies.iter().map(|body| body.outline.len()).sum::<usize>(),
        started.elapsed(),
        body_listings.iter().filter(|&&listed| listed > 0).count(),
        body_listings.iter().sum::<usize>(),
    );

    let (face, row, column) = busiest;
    let near = reader.reaches_near(face, row, column);
    let started = Instant::now();
    let curves = reader.curves(near)?;
    let read_in = started.elapsed();
    let points: usize = curves.iter().map(|curve| curve.points().len()).sum();
    println!(
        "busiest tile: {} reaches of {points} points, their curves read in {read_in:.1?}",
        near.len()
    );

    let started = Instant::now();
    let whole = planet.water()?.expect("the section is there");
    println!(
        "whole: {} reaches of {} points read in {:.1?}",
        whole.reaches.len(),
        whole.point_count(),
        started.elapsed()
    );
    Ok(())
}
