//! Rain, from water carried on the wind over the climate grid until it settles: air takes
//! water up over sea, carries it down the wind, and holds what its temperature at the ground
//! lets it. What is over that falls, so air pushed up a range rains on the near side and comes
//! down dry. Rising air rains faster than sinking air.
//!
//! Distances are Earth's whatever the planet's size, as the belts are, so the wind carries
//! water as far across the map as it does on Earth.

use glam::DVec3;

use super::belts::{Belts, EARTH_RADIUS_M};
use super::{Stencil, latitude_rad};
use crate::cube::CubeGrid;

/// Over how many metres up the air's water thins to 1/e. Remembered as 2 to 2.5 km and read
/// in no source.
const VAPOUR_SCALE_HEIGHT_M: f64 = 2_000.0;

/// The gas constant of water vapour, in J/kg/K.
const VAPOUR_GAS_CONSTANT_J_PER_KG_PER_K: f64 = 461.5;

/// 0 °C in kelvin.
const FREEZING_K: f64 = 273.15;

/// The Magnus formula for the pressure of vapour over water, `a exp(b T / (c + T))` in
/// pascals with T in °C (Alduchov and Eskridge 1996's constants, remembered).
const MAGNUS_PA: f64 = 610.94;
const MAGNUS_FACTOR: f64 = 17.625;
const MAGNUS_OFFSET_C: f64 = 243.04;

/// How many days sea takes to fill the air over it to what it can hold. A guess.
const SEA_FILL_DAYS: f64 = 3.0;

/// How many days air that is full and neither rising nor sinking takes to rain its water
/// out. A guess, by the 8 to 10 days water stays in Earth's air (van der Ent and Tuinenburg
/// 2017, Hydrol. Earth Syst. Sci. 21, 779-790).
const RAIN_OUT_DAYS: f64 = 10.0;

/// How many times as fast air rains where it rises most, and as slowly where it sinks most.
/// A guess.
const RISE_RAIN_FACTOR: f64 = 4.0;

/// The share of the rain on land that the land gives back to the air. A guess at Earth's.
const LAND_RETURNED_SHARE: f64 = 0.5;

/// How long a step of the carrying is, in days, and how many days are carried to settle:
/// about six times as long as water stays in the air. Chosen.
const STEP_DAYS: f64 = 0.25;
const SETTLING_DAYS: f64 = 60.0;

const DAY_S: f64 = 86_400.0;

/// How much water a column of air holds when full over ground at this temperature, in
/// millimetres of rain: the vapour the air at the ground can hold, thinning upward.
fn full_column_mm(ground_celsius: f64) -> f64 {
    let vapour_pa =
        MAGNUS_PA * libm::exp(MAGNUS_FACTOR * ground_celsius / (MAGNUS_OFFSET_C + ground_celsius));
    let vapour_kg_per_m3 =
        vapour_pa / (VAPOUR_GAS_CONSTANT_J_PER_KG_PER_K * (ground_celsius + FREEZING_K));
    vapour_kg_per_m3 * VAPOUR_SCALE_HEIGHT_M
}

/// East and north along the ground at a place, none at a pole.
fn east_and_north(direction: DVec3) -> (DVec3, DVec3) {
    let east = DVec3::Y.cross(direction).normalize_or_zero();
    (east, direction.cross(east))
}

/// Where the air now over each cell was a step ago: up the wind.
fn upwind_stencils(grid: CubeGrid, directions: &[DVec3], belts: &Belts) -> Vec<Stencil> {
    let step_rad_per_m_per_s = STEP_DAYS * DAY_S / EARTH_RADIUS_M;
    directions
        .iter()
        .map(|&direction| {
            let air = belts.air(latitude_rad(direction));
            let (east, north) = east_and_north(direction);
            let carried =
                (east * air.east_m_per_s + north * air.north_m_per_s) * step_rad_per_m_per_s;
            Stencil::new(grid, (direction - carried).normalize())
        })
        .collect()
}

/// The rain on every cell of the climate grid in a part of the year, in millimetres a day,
/// once the water in the air has settled under that part's winds and temperatures.
pub(super) fn settled_rain_mm_per_day(
    grid: CubeGrid,
    directions: &[DVec3],
    is_sea: &[bool],
    ground_celsius: &[f64],
    belts: &Belts,
) -> Vec<f32> {
    let stencils = upwind_stencils(grid, directions, belts);
    let full_mm: Vec<f32> = ground_celsius
        .iter()
        .map(|&celsius| full_column_mm(celsius) as f32)
        .collect();
    let rain_out_per_day: Vec<f32> = directions
        .iter()
        .map(|&direction| {
            let rise = belts.air(latitude_rad(direction)).rise;
            (libm::pow(RISE_RAIN_FACTOR, rise) / RAIN_OUT_DAYS) as f32
        })
        .collect();

    let mut column_mm = vec![0.0_f32; directions.len()];
    let mut carried_mm = column_mm.clone();
    let mut rain_mm_per_day = column_mm.clone();
    let step_days = STEP_DAYS as f32;
    for _ in 0..(SETTLING_DAYS / STEP_DAYS) as usize {
        for (cell, stencil) in stencils.iter().enumerate() {
            let arrived_mm = stencil.sample(&column_mm);
            let full_mm = full_mm[cell];
            let taken_up_mm_per_day = if is_sea[cell] {
                (full_mm - arrived_mm).max(0.0) / SEA_FILL_DAYS as f32
            } else {
                0.0
            };
            let fullness = (arrived_mm / full_mm).min(1.0);
            let rain = arrived_mm * fullness * rain_out_per_day[cell];
            let returned_share = if is_sea[cell] {
                0.0
            } else {
                LAND_RETURNED_SHARE as f32
            };
            let left_mm =
                arrived_mm + step_days * (taken_up_mm_per_day - rain * (1.0 - returned_share));
            let over_mm = (left_mm - full_mm).max(0.0);
            carried_mm[cell] = left_mm - over_mm;
            rain_mm_per_day[cell] = rain + over_mm / step_days;
        }
        std::mem::swap(&mut column_mm, &mut carried_mm);
    }
    rain_mm_per_day
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warm_air_holds_more_water_than_cold_and_about_earths_in_the_tropics() {
        assert!(full_column_mm(25.0) > 2.0 * full_column_mm(10.0));
        assert!(full_column_mm(-30.0) < 1.0);
        let tropics_mm = full_column_mm(27.0);
        assert!((30.0..80.0).contains(&tropics_mm), "{tropics_mm}");
    }

    /// The rain on a land in the trades with the sea to its east, in three strips from the
    /// east: the land before a range, the range, and the land past it. The range is ground
    /// colder than the land about it by `range_colder_c`.
    fn rain_across_a_land_mm_per_day(range_colder_c: f64) -> [f32; 3] {
        const SEA_C: f64 = 25.0;
        const LAND_HALF_WIDTH_RAD: f64 = 0.6;
        const RANGE_HALF_WIDTH_RAD: f64 = 0.1;
        const LAND_HALF_HEIGHT_RAD: f64 = 0.3;
        let grid = CubeGrid::new(32);
        let directions = super::super::cell_directions(grid);
        let east_of_middle_rad = |direction: DVec3| libm::atan2(-direction.z, direction.x);
        let is_land = |direction: DVec3| {
            east_of_middle_rad(direction).abs() < LAND_HALF_WIDTH_RAD
                && latitude_rad(direction).abs() < LAND_HALF_HEIGHT_RAD
        };
        let is_range =
            |direction: DVec3| east_of_middle_rad(direction).abs() < RANGE_HALF_WIDTH_RAD;
        let is_sea: Vec<bool> = directions
            .iter()
            .map(|&direction| !is_land(direction))
            .collect();
        let ground_celsius: Vec<f64> = directions
            .iter()
            .map(|&direction| {
                if is_land(direction) && is_range(direction) {
                    SEA_C - range_colder_c
                } else {
                    SEA_C
                }
            })
            .collect();
        let belts = Belts::new(0.0, LAND_HALF_HEIGHT_RAD + 0.1);
        let rain = settled_rain_mm_per_day(grid, &directions, &is_sea, &ground_celsius, &belts);
        let strip_mean = |in_strip: &dyn Fn(DVec3) -> bool| {
            let cells: Vec<f32> = directions
                .iter()
                .zip(&rain)
                .filter(|&(&direction, _)| is_land(direction) && in_strip(direction))
                .map(|(_, &rain)| rain)
                .collect();
            cells.iter().sum::<f32>() / cells.len() as f32
        };
        [
            strip_mean(&|direction| east_of_middle_rad(direction) > RANGE_HALF_WIDTH_RAD),
            strip_mean(&is_range),
            strip_mean(&|direction| east_of_middle_rad(direction) < -RANGE_HALF_WIDTH_RAD),
        ]
    }

    #[test]
    fn a_range_takes_the_rain_and_leaves_the_land_past_it_drier() {
        let [_, flat_middle, flat_lee] = rain_across_a_land_mm_per_day(0.0);
        let [_, range, lee] = rain_across_a_land_mm_per_day(20.0);
        assert!(
            range > flat_middle,
            "{range} on the range, {flat_middle} with none"
        );
        assert!(lee < flat_lee, "{lee} past the range, {flat_lee} with none");
    }

    #[test]
    fn land_far_down_the_wind_from_the_sea_is_drier_than_land_beside_it() {
        let [windward, _, lee] = rain_across_a_land_mm_per_day(0.0);
        assert!(
            lee < windward,
            "{lee} far from the sea, {windward} beside it"
        );
    }

    #[test]
    fn east_is_the_way_the_planet_turns_and_north_is_toward_plus_y() {
        let (east, north) = east_and_north(DVec3::X);
        assert_eq!((east, north), (DVec3::NEG_Z, DVec3::Y));
        assert_eq!(east_and_north(DVec3::Y).0, DVec3::ZERO);
    }
}
