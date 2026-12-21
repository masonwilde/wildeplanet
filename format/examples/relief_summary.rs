//! Prints how steep the test planet's ground is, by how high it stands, to read by eye: the
//! slope between cells a few apart at a spread of places over every face, worked out from the
//! test planet's own heights and no file.

use clap::Parser;
use glam::DVec3;
use wildeplanet_format::cube::{CubeGrid, Face};
use wildeplanet_format::test_planet;

/// Prints how steep the test planet's ground is, by how high it stands.
#[derive(Parser)]
struct Args {
    /// What the ground's noise reads.
    #[arg(long, default_value_t = 1)]
    seed: u32,
    /// The planet's radius in metres.
    #[arg(long, default_value_t = 333_772)]
    radius_m: u32,
    /// Cells a face side.
    #[arg(long, default_value_t = 16_384)]
    cells: u32,
    /// Places looked at along each face side.
    #[arg(long, default_value_t = 256)]
    places: u32,
    /// How many cells apart the two ends of a slope are.
    #[arg(long, default_value_t = 1)]
    across_cells: u32,
}

/// The bands of height the slopes are told by, each from its height in metres to the next's.
const BANDS_FROM_M: [i16; 6] = [i16::MIN, 0, 1_000, 2_000, 3_000, 4_000];

/// The shares of a band's slopes printed, as the slope that share of the band is gentler than.
const SHARES: [f64; 4] = [0.5, 0.9, 0.99, 0.999];

fn band_name(band: usize) -> String {
    match (band, BANDS_FROM_M.get(band + 1)) {
        (0, _) => "under the sea".to_owned(),
        (_, Some(to_m)) => format!("{} to {} m", BANDS_FROM_M[band], to_m),
        (_, None) => format!("over {} m", BANDS_FROM_M[band]),
    }
}

fn main() {
    let Args {
        seed,
        radius_m,
        cells,
        places,
        across_cells,
    } = Args::parse();
    let across = across_cells.clamp(1, cells - 1);
    let grid = CubeGrid::new(cells);
    let height_m =
        |direction: DVec3| f64::from(test_planet::solid_elevation_m(direction, seed, grid));
    let step = (cells / places).max(1);
    let mut slopes_deg: Vec<Vec<f64>> = vec![Vec::new(); BANDS_FROM_M.len()];
    let (mut lowest_m, mut highest_m) = (f64::INFINITY, f64::NEG_INFINITY);
    for face in Face::ALL {
        for row in (0..cells - across).step_by(step as usize) {
            for column in (0..cells - across).step_by(step as usize) {
                let here = grid.sample_direction(face, row, column);
                let down = grid.sample_direction(face, row + across, column);
                let along = grid.sample_direction(face, row, column + across);
                let here_m = height_m(here);
                let rise_down =
                    (height_m(down) - here_m) / (here.angle_between(down) * f64::from(radius_m));
                let rise_along =
                    (height_m(along) - here_m) / (here.angle_between(along) * f64::from(radius_m));
                let slope_deg = rise_down.hypot(rise_along).atan().to_degrees();
                let band = BANDS_FROM_M
                    .iter()
                    .rposition(|&from_m| here_m >= f64::from(from_m))
                    .expect("the lowest band starts at the least height");
                slopes_deg[band].push(slope_deg);
                (lowest_m, highest_m) = (lowest_m.min(here_m), highest_m.max(here_m));
            }
        }
    }
    let count: usize = slopes_deg.iter().map(Vec::len).sum();
    println!(
        "{count} places on {cells} cells a face at radius {radius_m} m, heights {lowest_m} to {highest_m} m"
    );
    println!(
        "slope between cells {across} apart, degrees, as the slope a share of the band is gentler than"
    );
    for (band, slopes) in slopes_deg.iter_mut().enumerate() {
        if slopes.is_empty() {
            continue;
        }
        slopes.sort_by(f64::total_cmp);
        let at_shares: Vec<String> = SHARES
            .iter()
            .map(|share| {
                let place = ((slopes.len() - 1) as f64 * share).round() as usize;
                format!("{} %: {:.1}", share * 100.0, slopes[place])
            })
            .collect();
        println!(
            "  {:>16}  {:>5.1} % of places  {}  steepest {:.1}",
            band_name(band),
            100.0 * slopes.len() as f64 / count as f64,
            at_shares.join("  "),
            slopes[slopes.len() - 1]
        );
    }
}
