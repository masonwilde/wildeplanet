//! Prints the test planet's cliffs to read by eye: how many lines, how long, how many close on
//! themselves, and how far they drop, worked out with no file.

use std::time::Instant;

use clap::Parser;
use wildeplanet_format::cube::CubeGrid;
use wildeplanet_format::test_planet;

/// Prints the test planet's cliffs.
#[derive(Parser)]
struct Args {
    /// What the ground's noise reads.
    #[arg(long, default_value_t = 1)]
    seed: u32,
    /// The planet's radius in metres.
    #[arg(long, default_value_t = 333_772)]
    radius_m: u32,
    /// Cells a face side of the ground.
    #[arg(long, default_value_t = 16_384)]
    cells: u32,
}

const M_PER_KM: f64 = 1_000.0;

/// The shares of the drops printed, as the drop that share of the points is less than.
const SHARES: [f64; 3] = [0.5, 0.9, 0.99];

fn main() {
    let Args {
        seed,
        radius_m,
        cells,
    } = Args::parse();
    let started = Instant::now();
    let landforms = test_planet::landforms(seed, radius_m, CubeGrid::new(cells));
    let seconds = started.elapsed().as_secs_f64();
    let lines = &landforms.lines;
    let points: usize = lines.iter().map(|line| line.points.len()).sum();
    let closed = lines.iter().filter(|line| line.is_closed).count();
    let length_km: f64 = lines
        .iter()
        .map(|line| {
            let places: Vec<_> = line.points.iter().map(|point| point.place()).collect();
            let open_length: f64 = places
                .windows(2)
                .map(|pair| pair[0].angle_between(pair[1]))
                .sum();
            let closing = match (line.is_closed, places.first(), places.last()) {
                (true, Some(first), Some(last)) => last.angle_between(*first),
                _ => 0.0,
            };
            (open_length + closing) * f64::from(radius_m) / M_PER_KM
        })
        .sum();
    let mut drops_m: Vec<f32> = lines
        .iter()
        .flat_map(|line| &line.points)
        .map(|point| point.top_elevation_m - point.foot_elevation_m)
        .collect();
    drops_m.sort_by(f32::total_cmp);
    println!(
        "{} cliff lines, {closed} closed, of {points} points, {length_km:.0} km in all, found in {seconds:.1} s",
        lines.len()
    );
    if let Some(&most_m) = drops_m.last() {
        let at_shares: Vec<String> = SHARES
            .iter()
            .map(|share| {
                let place = ((drops_m.len() - 1) as f64 * share).round() as usize;
                format!("{} %: {:.0} m", share * 100.0, drops_m[place])
            })
            .collect();
        println!(
            "drop from top to foot  {}  most {most_m:.0} m",
            at_shares.join("  ")
        );
    }
    let longest = lines
        .iter()
        .map(|line| line.points.len())
        .max()
        .unwrap_or(0);
    println!("longest line {longest} points");
}
