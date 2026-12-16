//! The test planet's climate, from its orbit and its ground: a year of temperature and of rain
//! on a grid of its own, and what grows on any cell of the ground.
//!
//! Each step reads only the ones before it. Sunlight by latitude and day comes of the tilt
//! ([`sunlight`]). Temperature at sea level comes of an energy balance of each place alone,
//! over land and over sea ([`energy_balance`]), mixed by how much sea lies about a cell, and
//! falls with height. The belts the air turns over in come of the day's length ([`belts`]).
//! Rain comes of water carried on their winds ([`moisture`]). What grows comes of the
//! Köppen-Geiger class of a cell's year ([`vegetation`]).
//!
//! It is a model small enough for a test fixture and no forecast: one tropical cell a side
//! however fast the planet turns, no ocean currents, and no ice that turns sunlight away.

mod belts;
mod energy_balance;
mod moisture;
mod sunlight;
mod vegetation;

use std::f64::consts::FRAC_PI_2;
use std::io;
use std::thread;

use glam::DVec3;

use self::belts::Belts;
use self::energy_balance::SeaLevelYears;
pub use self::vegetation::Vegetation;
use super::solid_elevation_m;
use crate::biome::Biome;
use crate::bytes::malformed;
use crate::climate::koppen::Year;
use crate::climate::{YEAR_PART_COUNT, rain, temperature};
use crate::cube::{CubeGrid, Face};
use crate::field::{Field, Values};
use crate::orbit::Orbit;
use crate::planet_ground::is_under_sea;

/// How many cells a face side the climate grid has, where the ground's has as many. At
/// Earth's size a cell is 78 km across (worked out).
const CLIMATE_CELLS_PER_SIDE: u32 = 128;

/// How much colder air is for each metre up, in °C: the standard atmosphere's.
const LAPSE_C_PER_M: f64 = 0.0065;

/// How far about a cell its sea is counted, in radians: the spread of the weights, 5°. A
/// guess.
const SEA_REACH_RAD: f64 = 5.0 * FRAC_PI_2 / 90.0;

/// How far a pass of averaging a cell with its four neighbours spreads a value, in cells
/// squared: two of the five weights lie a cell away along each axis (worked out).
const PASS_SPREAD_CELLS_SQUARED: f64 = 0.4;

/// How many belts of latitude the warmest is sought among, at most. Chosen.
const MAX_LATITUDE_BAND_COUNT: usize = 90;

/// The fewest days a year may have. The sunlight is a day's mean, which is no mean of
/// anything where the day is not short beside the year. Chosen.
const MIN_DAYS_PER_YEAR: f64 = 10.0;

/// The year's parts are counted from the northern winter solstice.
pub const FIRST_START_YEAR_FRACTION: f64 = 0.0;

/// How far north of the equator a direction points.
fn latitude_rad(direction: DVec3) -> f64 {
    libm::asin(direction.y.clamp(-1.0, 1.0))
}

/// The four cells of a grid about a direction and how much of each a value there is made of.
struct Stencil {
    samples: [u32; 4],
    weights: [f32; 4],
}

impl Stencil {
    fn new(grid: CubeGrid, direction: DVec3) -> Stencil {
        let (face, u, v) = grid.face_and_coordinates(direction);
        // A cell's sample is at its middle, half a cell in from its sides.
        let (column_place, row_place) = (u - 0.5, v - 0.5);
        let (column, row) = (column_place.floor(), row_place.floor());
        let (toward_next_column, toward_next_row) = (column_place - column, row_place - row);
        let corner = |row_step: i64, column_step: i64| {
            let (face, row, column) =
                grid.wrapped_sample(face, row as i64 + row_step, column as i64 + column_step);
            let row_weight = if row_step == 0 {
                1.0 - toward_next_row
            } else {
                toward_next_row
            };
            let column_weight = if column_step == 0 {
                1.0 - toward_next_column
            } else {
                toward_next_column
            };
            (
                grid.sample_index(face, row, column) as u32,
                (row_weight * column_weight) as f32,
            )
        };
        let corners = [corner(0, 0), corner(0, 1), corner(1, 0), corner(1, 1)];
        Stencil {
            samples: corners.map(|(sample, _)| sample),
            weights: corners.map(|(_, weight)| weight),
        }
    }

    /// The value at the stencil's direction of a grid's values in grid order.
    fn sample(&self, values: &[f32]) -> f32 {
        (0..self.samples.len())
            .map(|corner| self.weights[corner] * values[self.samples[corner] as usize])
            .sum()
    }
}

/// The direction to each of a grid's cells, in grid order.
fn cell_directions(grid: CubeGrid) -> Vec<DVec3> {
    let cells_per_side = grid.cells_per_side();
    let mut directions = Vec::with_capacity(grid.sample_count());
    for face in Face::ALL {
        for row in 0..cells_per_side {
            for column in 0..cells_per_side {
                directions.push(grid.sample_direction(face, row, column));
            }
        }
    }
    directions
}

/// How much of what lies about each cell is sea, from nought to one: the cells' sea spread
/// [`SEA_REACH_RAD`] wide.
fn sea_shares(grid: CubeGrid, is_sea: &[bool]) -> Vec<f32> {
    let cells_per_side = grid.cells_per_side();
    let mut neighbours = Vec::with_capacity(is_sea.len());
    for face in Face::ALL {
        for row in 0..i64::from(cells_per_side) {
            for column in 0..i64::from(cells_per_side) {
                neighbours.push([(-1, 0), (1, 0), (0, -1), (0, 1)].map(
                    |(row_step, column_step)| {
                        let (face, row, column) =
                            grid.wrapped_sample(face, row + row_step, column + column_step);
                        grid.sample_index(face, row, column)
                    },
                ));
            }
        }
    }
    let cell_rad = FRAC_PI_2 / f64::from(cells_per_side);
    let pass_count = ((SEA_REACH_RAD / cell_rad).powi(2) / PASS_SPREAD_CELLS_SQUARED).ceil();
    let mut shares: Vec<f32> = is_sea.iter().map(|&sea| f32::from(u8::from(sea))).collect();
    let mut spread = shares.clone();
    for _ in 0..pass_count as usize {
        for (cell, neighbours) in neighbours.iter().enumerate() {
            let about: f32 = neighbours.iter().map(|&neighbour| shares[neighbour]).sum();
            spread[cell] = (shares[cell] + about) / (neighbours.len() + 1) as f32;
        }
        std::mem::swap(&mut shares, &mut spread);
    }
    shares
}

/// The latitude whose cells are warmest together in each part of the year.
fn warmest_latitudes_rad(
    grid: CubeGrid,
    directions: &[DVec3],
    sea_level_celsius: &[[f64; YEAR_PART_COUNT]],
) -> [f64; YEAR_PART_COUNT] {
    let band_count = (2 * grid.cells_per_side() as usize).clamp(1, MAX_LATITUDE_BAND_COUNT);
    let band_of = |direction: DVec3| {
        let from_south = latitude_rad(direction) / FRAC_PI_2 / 2.0 + 0.5;
        ((from_south * band_count as f64) as usize).min(band_count - 1)
    };
    let band_latitude_rad =
        |band: usize| ((band as f64 + 0.5) / band_count as f64 - 0.5) * 2.0 * FRAC_PI_2;
    let mut sums = vec![[0.0; YEAR_PART_COUNT]; band_count];
    let mut counts = vec![0_u32; band_count];
    for (direction, year) in directions.iter().zip(sea_level_celsius) {
        let band = band_of(*direction);
        counts[band] += 1;
        for part in 0..YEAR_PART_COUNT {
            sums[band][part] += year[part];
        }
    }
    std::array::from_fn(|part| {
        let warmest = (0..band_count)
            .filter(|&band| counts[band] > 0)
            .max_by(|&a, &b| {
                let mean = |band: usize| sums[band][part] / f64::from(counts[band]);
                mean(a).total_cmp(&mean(b))
            })
            .expect("a grid has a cell in some band");
        band_latitude_rad(warmest)
    })
}

/// The test planet's climate: a year of temperature and of rain on the climate grid.
pub struct Climate {
    grid: CubeGrid,
    /// How high the ground stands under each cell's middle, nought over sea, in metres.
    ground_elevation_m: Vec<f32>,
    /// Part after part of the year, each the grid's cells in grid order.
    sea_level_celsius: Vec<f32>,
    rain_mm_per_day: Vec<f32>,
}

impl Climate {
    /// The climate of the test planet of a seed under an orbit, on a grid no finer than the
    /// ground's, refusing an orbit the file refuses and a year of fewer than
    /// [`MIN_DAYS_PER_YEAR`] days.
    pub fn new(seed: u32, orbit: &Orbit, ground_grid: CubeGrid) -> io::Result<Climate> {
        orbit.validate()?;
        if orbit.year_s < MIN_DAYS_PER_YEAR * orbit.day_s {
            return Err(malformed("a year too few days long for a climate"));
        }
        let grid = CubeGrid::new(ground_grid.cells_per_side().min(CLIMATE_CELLS_PER_SIDE));
        let directions = cell_directions(grid);
        let solid_elevations_m: Vec<i16> = directions
            .iter()
            .map(|&direction| solid_elevation_m(direction, seed, grid))
            .collect();
        let is_sea: Vec<bool> = solid_elevations_m
            .iter()
            .map(|&solid_m| is_under_sea(solid_m))
            .collect();
        let ground_elevation_m: Vec<f32> = solid_elevations_m
            .iter()
            .map(|&solid_m| f32::from(solid_m.max(0)))
            .collect();

        let years = SeaLevelYears::new(orbit);
        let sea_level_years: Vec<_> = directions
            .iter()
            .zip(sea_shares(grid, &is_sea))
            .map(|(&direction, sea_share)| {
                years.year(latitude_rad(direction), f64::from(sea_share))
            })
            .collect();

        let cell_width_rad = belts::tropical_cell_width_rad(orbit);
        let warmest_rad = warmest_latitudes_rad(grid, &directions, &sea_level_years);
        let part_rain = |part: usize| {
            let ground_celsius: Vec<f64> = sea_level_years
                .iter()
                .zip(&ground_elevation_m)
                .map(|(year, &elevation_m)| year[part] - LAPSE_C_PER_M * f64::from(elevation_m))
                .collect();
            let belts = Belts::new(warmest_rad[part], cell_width_rad);
            moisture::settled_rain_mm_per_day(grid, &directions, &is_sea, &ground_celsius, &belts)
        };
        let part_rain = &part_rain;
        let rain_mm_per_day: Vec<f32> = thread::scope(|scope| {
            let parts: Vec<_> = (0..YEAR_PART_COUNT)
                .map(|part| scope.spawn(move || part_rain(part)))
                .collect();
            parts
                .into_iter()
                .flat_map(|part| part.join().expect("a part's rain was worked out"))
                .collect()
        });
        let sea_level_celsius = (0..YEAR_PART_COUNT)
            .flat_map(|part| sea_level_years.iter().map(move |year| year[part] as f32))
            .collect();
        Ok(Climate {
            grid,
            ground_elevation_m,
            sea_level_celsius,
            rain_mm_per_day,
        })
    }

    pub fn grid(&self) -> CubeGrid {
        self.grid
    }

    /// One part of the year of values held part after part.
    fn part<'a>(&self, values: &'a [f32], part: usize) -> &'a [f32] {
        let cell_count = self.grid.sample_count();
        &values[part * cell_count..(part + 1) * cell_count]
    }

    /// The `temperature` field: each cell's year at the height of the ground under its middle.
    pub fn temperature_field(&self) -> io::Result<Field> {
        let stored_numbers = (0..YEAR_PART_COUNT)
            .flat_map(|part| {
                self.part(&self.sea_level_celsius, part)
                    .iter()
                    .zip(&self.ground_elevation_m)
            })
            .map(|(&sea_level_c, &elevation_m)| {
                let celsius = f64::from(sea_level_c) - LAPSE_C_PER_M * f64::from(elevation_m);
                temperature::stored_number(Some(celsius))
            })
            .collect();
        Field::new(
            temperature::description(self.grid, FIRST_START_YEAR_FRACTION),
            Values::I16(stored_numbers),
        )
    }

    /// The `rain` field.
    pub fn rain_field(&self) -> io::Result<Field> {
        let stored_numbers = self
            .rain_mm_per_day
            .iter()
            .map(|&mm_per_day| rain::stored_number(Some(f64::from(mm_per_day))))
            .collect();
        Field::new(
            rain::description(self.grid, FIRST_START_YEAR_FRACTION),
            Values::U16(stored_numbers),
        )
    }

    /// The year in a direction on ground standing this high, and the year at sea level under
    /// it: the climate of the cells about it, its temperature set to the height.
    pub fn years(&self, direction: DVec3, elevation_m: f64) -> (Year, Year) {
        let stencil = Stencil::new(self.grid, direction);
        let sea_level_celsius: [f64; YEAR_PART_COUNT] = std::array::from_fn(|part| {
            f64::from(stencil.sample(self.part(&self.sea_level_celsius, part)))
        });
        let sea_level_year = Year {
            celsius: sea_level_celsius,
            rain_mm_per_day: std::array::from_fn(|part| {
                f64::from(stencil.sample(self.part(&self.rain_mm_per_day, part)))
            }),
            first_start_year_fraction: FIRST_START_YEAR_FRACTION,
        };
        let ground_year = Year {
            celsius: sea_level_celsius.map(|celsius| celsius - LAPSE_C_PER_M * elevation_m),
            ..sea_level_year
        };
        (ground_year, sea_level_year)
    }

    /// What grows in a direction where the solid ground stands this high, nothing known under
    /// the sea.
    pub fn vegetation(&self, direction: DVec3, solid_elevation_m: i16) -> Option<Vegetation> {
        if is_under_sea(solid_elevation_m) {
            return None;
        }
        let (ground_year, sea_level_year) = self.years(direction, f64::from(solid_elevation_m));
        Some(vegetation::vegetation(&ground_year, &sea_level_year))
    }

    /// The biome [`Climate::vegetation`] grows there.
    pub fn biome(&self, direction: DVec3, solid_elevation_m: i16) -> Option<Biome> {
        self.vegetation(direction, solid_elevation_m)
            .map(|grown| grown.biome)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: u32 = 3;

    fn climate() -> Climate {
        Climate::new(SEED, &Orbit::EARTH, CubeGrid::new(32)).unwrap()
    }

    #[test]
    fn a_value_between_cells_is_made_of_the_cells_about_it_across_seams_and_corners() {
        let grid = CubeGrid::new(16);
        // A value that changes smoothly round the whole sphere, so a stencil that took a cell
        // from the wrong side of a seam would be far out.
        let value_at = |direction: DVec3| (direction.x + 2.0 * direction.y - direction.z) as f32;
        let values: Vec<f32> = cell_directions(grid).into_iter().map(value_at).collect();
        let cell_rad = (FRAC_PI_2 / 16.0) as f32;
        let fine = CubeGrid::new(40);
        for direction in cell_directions(fine) {
            let stencil = Stencil::new(grid, direction);
            let weight: f32 = stencil.weights.iter().sum();
            assert!((weight - 1.0).abs() < 1e-5, "weights sum to {weight}");
            let sampled = stencil.sample(&values);
            assert!(
                (sampled - value_at(direction)).abs() < 3.0 * cell_rad,
                "{sampled} for {} at {direction}",
                value_at(direction)
            );
        }
        let at_a_cell = Stencil::new(grid, grid.sample_direction(Face::PlusX, 5, 7));
        let cell = grid.sample_index(Face::PlusX, 5, 7);
        assert!((at_a_cell.sample(&values) - values[cell]).abs() < 1e-5);
    }

    #[test]
    fn the_sea_about_a_cell_is_all_of_it_far_out_to_sea_and_none_far_inland() {
        let grid = CubeGrid::new(32);
        let directions = cell_directions(grid);
        let is_sea: Vec<bool> = directions
            .iter()
            .map(|direction| direction.x > 0.0)
            .collect();
        let shares = sea_shares(grid, &is_sea);
        let share_at = |direction: DVec3| {
            let (face, row, column) = grid.sample_containing(direction);
            shares[grid.sample_index(face, row, column)]
        };
        assert!(share_at(DVec3::X) > 0.99);
        assert!(share_at(DVec3::NEG_X) < 0.01);
        let coast = share_at(DVec3::new(0.01, 0.3, 1.0).normalize());
        assert!((0.3..0.7).contains(&coast), "{coast} on the coast");
    }

    #[test]
    fn higher_ground_is_colder_and_no_wetter_or_drier() {
        let climate = climate();
        let direction = DVec3::new(0.3, 0.5, -0.8).normalize();
        let (low, sea_level) = climate.years(direction, 0.0);
        let (high, sea_level_under_high) = climate.years(direction, 3_000.0);
        assert_eq!(low, sea_level);
        assert_eq!(sea_level, sea_level_under_high);
        assert_eq!(high.rain_mm_per_day, low.rain_mm_per_day);
        for part in 0..YEAR_PART_COUNT {
            assert!(high.celsius[part] < low.celsius[part] - 10.0, "part {part}");
        }
    }

    #[test]
    fn the_warmest_latitude_is_north_in_the_northern_summer_and_south_in_its_winter() {
        let grid = CubeGrid::new(32);
        let directions = cell_directions(grid);
        let years = SeaLevelYears::new(&Orbit::EARTH);
        let all_sea: Vec<_> = directions
            .iter()
            .map(|&direction| years.year(latitude_rad(direction), 1.0))
            .collect();
        let warmest_rad = warmest_latitudes_rad(grid, &directions, &all_sea);
        let (winter, summer) = (2, 8);
        assert!(
            warmest_rad[summer] > 0.0 && warmest_rad[winter] < 0.0,
            "{warmest_rad:?}"
        );
    }

    #[test]
    fn the_stored_temperature_is_the_year_at_each_cells_own_ground() {
        let climate = climate();
        let field = climate.temperature_field().unwrap();
        let grid = climate.grid();
        assert_eq!(field.description().grid(), grid);
        for (cell, direction) in cell_directions(grid).into_iter().enumerate() {
            let elevation_m = f64::from(climate.ground_elevation_m[cell]);
            let (year, _) = climate.years(direction, elevation_m);
            for part in [0, 6] {
                let stored_c = field.value(part, cell).unwrap();
                assert!(
                    (stored_c - year.celsius[part]).abs() <= temperature::SCALE_C,
                    "cell {cell}, part {part}"
                );
            }
        }
    }

    #[test]
    fn the_climate_grid_is_no_finer_than_the_ground_and_no_wider_than_its_own() {
        let narrow = Climate::new(SEED, &Orbit::EARTH, CubeGrid::new(8)).unwrap();
        assert_eq!(narrow.grid(), CubeGrid::new(8));
        let wide = Climate::new(SEED, &Orbit::EARTH, CubeGrid::new(4_096)).unwrap();
        assert_eq!(wide.grid(), CubeGrid::new(CLIMATE_CELLS_PER_SIDE));
    }
}
