//! Prints what a planet's climate comes to, for reading by eye: its orbit, how much of a
//! ground of up to 1,024 cells a face is land and how high it stands, the mean temperature
//! and rain of the planet and of each belt of latitude, the share of the climate grid in each
//! Köppen-Geiger group, and the share of the land in each biome with its mean root depth.

use std::collections::BTreeMap;
use std::f64::consts::FRAC_PI_2;
use std::fs;
use std::io::{self, BufReader};
use std::path::PathBuf;

use clap::Parser;
use glam::DVec3;
use wildeplanet_format::biome::{self, BiomeNumbers};
use wildeplanet_format::climate::koppen::{self, Class, Group};
use wildeplanet_format::climate::{YEAR_PART_COUNT, rain, temperature};
use wildeplanet_format::cube::{CubeGrid, Face};
use wildeplanet_format::field::Field;
use wildeplanet_format::ground::GroundReader;
use wildeplanet_format::planet::PlanetReader;
use wildeplanet_format::planet_ground::PlanetGround;
use wildeplanet_format::root_depth;
use wildeplanet_format::water::{Downstream, ReachPoint, Water};

/// How many degrees of latitude a printed belt covers.
const BELT_DEGREES: f64 = 15.0;

/// The widest ground that is read whole to say how much of it is land.
const MAX_WHOLE_GROUND_CELLS_PER_SIDE: u32 = 1_024;

/// Prints what a planet's climate comes to: its orbit, land, temperature, rain and biomes.
#[derive(Parser)]
struct Args {
    /// The planet file to read.
    planet: PathBuf,
}

/// A weighted mean being summed.
#[derive(Clone, Copy, Default)]
struct Mean {
    sum: f64,
    weight: f64,
}

impl Mean {
    fn add(&mut self, value: f64, weight: f64) {
        self.sum += value * weight;
        self.weight += weight;
    }

    fn value(self) -> f64 {
        self.sum / self.weight
    }
}

/// Each of a grid's cells in grid order: its sample, its latitude in degrees and the solid
/// angle it covers.
fn cells(grid: CubeGrid) -> impl Iterator<Item = (usize, f64, f64)> {
    let cells_per_side = grid.cells_per_side();
    Face::ALL.into_iter().flat_map(move |face| {
        (0..cells_per_side).flat_map(move |row| {
            (0..cells_per_side).map(move |column| {
                let direction = grid.sample_direction(face, row, column);
                (
                    grid.sample_index(face, row, column),
                    direction.y.asin().to_degrees(),
                    grid.cell_solid_angle(row, column),
                )
            })
        })
    })
}

fn year_of(field: &Field, sample: usize) -> [f64; YEAR_PART_COUNT] {
    std::array::from_fn(|part| field.value(part, sample).unwrap_or(f64::NAN))
}

fn print_climate(temperature_year: &Field, rain_year: &Field) -> io::Result<()> {
    let grid = temperature_year.description().grid();
    let belt_count = (2.0 * FRAC_PI_2.to_degrees() / BELT_DEGREES) as usize;
    let mut belts = vec![[Mean::default(); 4]; belt_count];
    let mut planet = [Mean::default(); 2];
    for (sample, latitude_deg, solid_angle) in cells(grid) {
        let celsius = year_of(temperature_year, sample);
        let mm_per_day = year_of(rain_year, sample);
        let year_mean = |year: &[f64]| year.iter().sum::<f64>() / year.len() as f64;
        let coldest = celsius.iter().copied().fold(f64::MAX, f64::min);
        let warmest = celsius.iter().copied().fold(f64::MIN, f64::max);
        let belt = (((latitude_deg + 90.0) / BELT_DEGREES) as usize).min(belt_count - 1);
        let values = [
            year_mean(&celsius),
            coldest,
            warmest,
            year_mean(&mm_per_day),
        ];
        for (mean, value) in belts[belt].iter_mut().zip(values) {
            mean.add(value, solid_angle);
        }
        planet[0].add(values[0], solid_angle);
        planet[1].add(values[3], solid_angle);
    }
    println!(
        "climate on {} cells a face: mean {:.1} °C, rain {:.2} mm/day",
        grid.cells_per_side(),
        planet[0].value(),
        planet[1].value()
    );
    println!("  latitude      mean °C  coldest part  warmest part  rain mm/day");
    for (belt, means) in belts.iter().enumerate().rev() {
        let south_deg = belt as f64 * BELT_DEGREES - 90.0;
        println!(
            "  {:>4} to {:>4}  {:>7.1}  {:>12.1}  {:>12.1}  {:>11.2}",
            south_deg,
            south_deg + BELT_DEGREES,
            means[0].value(),
            means[1].value(),
            means[2].value(),
            means[3].value()
        );
    }

    let mut groups: BTreeMap<String, f64> = BTreeMap::new();
    let classes = koppen::classes(temperature_year, rain_year)?;
    let whole_sphere: f64 = cells(grid).map(|(_, _, solid_angle)| solid_angle).sum();
    for (sample, _, solid_angle) in cells(grid) {
        let group = classes[sample].map(Class::group);
        let name = group.map_or("not known".to_owned(), |group: Group| format!("{group:?}"));
        *groups.entry(name).or_default() += solid_angle / whole_sphere;
    }
    println!("  Köppen groups of the climate grid, land and sea:");
    for (group, share) in groups {
        println!("    {group}: {:.1} %", 100.0 * share);
    }
    Ok(())
}

fn print_vegetation(biome_field: &Field, root_depth_field: Option<&Field>) {
    let grid = biome_field.description().grid();
    let biome_numbers = BiomeNumbers::new(biome_field.description());
    let mut biomes: BTreeMap<&str, (f64, Mean)> = BTreeMap::new();
    let mut land = 0.0;
    for (sample, _, solid_angle) in cells(grid) {
        let stored_number = biome_field.values().stored_number(sample) as u8;
        let Some(biome) = biome_numbers.biome(stored_number) else {
            continue;
        };
        land += solid_angle;
        let (area, depth_m) = biomes.entry(biome.name()).or_default();
        *area += solid_angle;
        if let Some(root_depth_m) = root_depth_field.and_then(|field| field.value(0, sample)) {
            depth_m.add(root_depth_m, solid_angle);
        }
    }
    println!("  biomes of the land, with the mean root depth:");
    for (name, (area, depth_m)) in biomes {
        println!(
            "    {:>5.1} %  {:.2} m  {name}",
            100.0 * area / land,
            depth_m.value()
        );
    }
}

/// Prints how many rivers there are, how long, how much the greatest carries and, where the
/// ground is held, how far under it their beds are cut.
fn print_rivers(rivers: &Water, radius_m: f64, ground: Option<&PlanetGround>) {
    let direction = |point: &ReachPoint| DVec3::from(point.direction.map(f64::from));
    let (mut length_m, mut greatest_flow, mut deepest_cut_m) = (0.0, 0f32, 0f32);
    let mut cut_m = Mean::default();
    for reach in &rivers.reaches {
        for pair in reach.points.windows(2) {
            length_m += radius_m * direction(&pair[0]).angle_between(direction(&pair[1]));
        }
        for point in &reach.points {
            greatest_flow = greatest_flow.max(point.flow_m3_per_s);
            let Some(ground) = ground else { continue };
            let (face, row, column) = ground.grid().sample_containing(direction(point));
            let ground_m = ground.solid_elevation_m(ground.grid().sample_index(face, row, column));
            if ground_m >= 0.0 {
                let here_m = (ground_m - point.bed_elevation_m).max(0.0);
                cut_m.add(f64::from(here_m), 1.0);
                deepest_cut_m = deepest_cut_m.max(here_m);
            }
        }
    }
    let mouths = rivers
        .reaches
        .iter()
        .filter(|reach| reach.downstream == Downstream::Nothing);
    println!(
        "rivers: {} reaches of {} points, {} mouths, {:.0} km in all, the greatest carrying {:.1} m³/s",
        rivers.reaches.len(),
        rivers.point_count(),
        mouths.count(),
        length_m / 1_000.0,
        greatest_flow
    );
    let bodies = &rivers.bodies;
    let reaches_into_bodies = rivers
        .reaches
        .iter()
        .filter(|reach| matches!(reach.downstream, Downstream::Body(_)));
    let highest_m = bodies
        .iter()
        .map(|body| body.water_elevation_m)
        .reduce(f32::max);
    println!(
        "lakes: {}, {} with a river leaving, {} reaches flowing into them, outlines of {} corners at the most, the highest at {:.0} m",
        bodies.len(),
        bodies.iter().filter(|body| body.outlet.is_some()).count(),
        reaches_into_bodies.count(),
        bodies
            .iter()
            .map(|body| body.outline.len())
            .max()
            .unwrap_or(0),
        highest_m.unwrap_or(0.0)
    );
    if ground.is_some() && cut_m.weight > 0.0 {
        println!(
            "  beds cut under the ground: {:.0} m on average, {:.0} m at the deepest",
            cut_m.value(),
            deepest_cut_m
        );
    }
}

/// Prints how much of the planet is land and how high it stands.
fn print_ground(ground: &PlanetGround) {
    let (mut land, mut whole) = (Mean::default(), 0.0);
    for (sample, _, solid_angle) in cells(ground.grid()) {
        whole += solid_angle;
        let solid_m = ground.solid_elevation_m(sample);
        if solid_m >= 0.0 {
            land.add(f64::from(solid_m), solid_angle);
        }
    }
    println!(
        "ground: {:.1} % land, standing {:.0} m on average",
        100.0 * land.weight / whole,
        land.value()
    );
}

fn main() -> io::Result<()> {
    let path = Args::parse().planet;
    let mut planet = PlanetReader::open(BufReader::new(fs::File::open(&path)?))?;
    let ground_cells_per_side = GroundReader::open(fs::File::open(&path)?)?
        .layout()
        .blocks
        .grid
        .cells_per_side();
    let ground = (ground_cells_per_side <= MAX_WHOLE_GROUND_CELLS_PER_SIDE)
        .then(|| PlanetGround::read(BufReader::new(fs::File::open(&path)?)))
        .transpose()?;
    if let Some(ground) = &ground {
        print_ground(ground);
    }
    let radius_m = f64::from(planet.header.radius_m);
    match planet.water()? {
        Some(rivers) => print_rivers(&rivers, radius_m, ground.as_ref()),
        None => println!("no rivers"),
    }
    match planet.orbit()? {
        Some(orbit) => println!(
            "orbit: tilt {:.2}°, day {:.2} h, year {:.2} days of 24 h",
            orbit.axial_tilt_rad.to_degrees(),
            orbit.day_s / 3_600.0,
            orbit.year_s / 86_400.0
        ),
        None => println!("no orbit"),
    }
    let temperature_year = planet.read_field(temperature::NAME)?;
    let rain_year = planet.read_field(rain::NAME)?;
    match (temperature_year, rain_year) {
        (Some(temperature_year), Some(rain_year)) => print_climate(&temperature_year, &rain_year)?,
        _ => println!("no climate"),
    }
    match planet.read_field(biome::NAME)? {
        Some(biome_field) => {
            let root_depth_field = planet.read_field(root_depth::NAME)?;
            print_vegetation(&biome_field, root_depth_field.as_ref());
        }
        None => println!("no biome"),
    }
    Ok(())
}
