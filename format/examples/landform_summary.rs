//! Prints the test planet's landforms to read by eye, kind by kind: how many lines, how long,
//! how many close on themselves, and how far each point's top stands over its foot; then its
//! summits and passes, and how many ridges hold two summits a pass could lie between. Worked
//! out with no file.

use std::collections::HashSet;
use std::time::Instant;

use clap::Parser;
use wildeplanet_format::cube::CubeGrid;
use wildeplanet_format::landforms::{LandformLine, Landforms, RIDGE};
use wildeplanet_format::point_landforms::{self, PointLandforms};
use wildeplanet_format::test_planet;

/// Prints the test planet's landforms.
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

/// The shares printed, as the value that share of the points or lines is less than.
const SHARES: [f64; 4] = [0.1, 0.5, 0.9, 0.99];

fn main() {
    let Args {
        seed,
        radius_m,
        cells,
    } = Args::parse();
    let started = Instant::now();
    let landforms = test_planet::landforms(seed, radius_m, CubeGrid::new(cells));
    println!("found in {:.1} s", started.elapsed().as_secs_f64());
    for (kind, name) in landforms.kinds.iter().enumerate() {
        let lines: Vec<&LandformLine> = landforms
            .lines
            .iter()
            .filter(|line| usize::from(line.kind) == kind)
            .collect();
        print_kind(name, &lines, f64::from(radius_m));
    }
    let started = Instant::now();
    let points = test_planet::point_landforms(&landforms, radius_m);
    println!("points found in {:.1} s", started.elapsed().as_secs_f64());
    for (kind, name) in points.kinds.iter().enumerate() {
        let elevations_m: Vec<f64> = points
            .points
            .iter()
            .filter(|point| usize::from(point.kind) == kind)
            .map(|point| f64::from(point.elevation_m))
            .collect();
        println!("{name}: {} points", elevations_m.len());
        print_shares("  elevation, m", elevations_m);
    }
    print_summits_a_ridge(&landforms, &points);
}

/// How many ridge lines hold no summit, one, and two or more, and how many pairs of summits
/// run one after another along a ridge: those a pass can lie between.
fn print_summits_a_ridge(landforms: &Landforms, points: &PointLandforms) {
    let (Some(ridge), Some(summit)) = (
        landforms.kind_number(RIDGE),
        points.kind_number(point_landforms::SUMMIT),
    ) else {
        return;
    };
    let summits: HashSet<[u32; 3]> = points
        .points
        .iter()
        .filter(|point| point.kind == summit)
        .map(|point| point.direction.map(f32::to_bits))
        .collect();
    let mut lines_by_summits = [0usize; 3];
    let mut pairs = 0;
    for line in landforms.lines.iter().filter(|line| line.kind == ridge) {
        let on_line = line
            .points
            .iter()
            .filter(|point| summits.contains(&point.direction.map(f32::to_bits)))
            .count();
        lines_by_summits[on_line.min(2)] += 1;
        pairs += on_line.saturating_sub(1);
    }
    let [none, one, more] = lines_by_summits;
    println!(
        "ridge lines with no summit {none}, one {one}, two or more {more}; \
         summits one after another along a ridge {pairs}"
    );
}

fn print_kind(name: &str, lines: &[&LandformLine], radius_m: f64) {
    let points: usize = lines.iter().map(|line| line.points.len()).sum();
    let closed = lines.iter().filter(|line| line.is_closed).count();
    let lengths_km: Vec<f64> = lines
        .iter()
        .map(|line| length_km(line, radius_m))
        .collect();
    println!(
        "{name}: {} lines, {closed} closed, of {points} points, {:.0} km in all",
        lines.len(),
        lengths_km.iter().sum::<f64>()
    );
    let drops_m: Vec<f64> = lines
        .iter()
        .flat_map(|line| &line.points)
        .map(|point| f64::from(point.top_elevation_m - point.foot_elevation_m))
        .collect();
    print_shares("  top over foot, m", drops_m);
    print_shares("  line length, km", lengths_km);
    let point_counts: Vec<f64> = lines.iter().map(|line| line.points.len() as f64).collect();
    print_shares("  points a line", point_counts);
}

/// A line's length along its points, closing back to its first if it is closed.
fn length_km(line: &LandformLine, radius_m: f64) -> f64 {
    let places: Vec<_> = line.points.iter().map(|point| point.place()).collect();
    let open_length: f64 = places
        .windows(2)
        .map(|pair| pair[0].angle_between(pair[1]))
        .sum();
    let closing = match (line.is_closed, places.first(), places.last()) {
        (true, Some(first), Some(last)) => last.angle_between(*first),
        _ => 0.0,
    };
    (open_length + closing) * radius_m / M_PER_KM
}

fn print_shares(label: &str, mut values: Vec<f64>) {
    values.sort_by(f64::total_cmp);
    let Some(&most) = values.last() else {
        return;
    };
    let at_shares: Vec<String> = SHARES
        .iter()
        .map(|share| {
            let place = ((values.len() - 1) as f64 * share).round() as usize;
            format!("{} %: {:.1}", share * 100.0, values[place])
        })
        .collect();
    println!("{label}  {}  most {most:.1}", at_shares.join("  "));
}
