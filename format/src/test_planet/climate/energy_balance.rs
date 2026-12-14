//! The year of air temperature at sea level over land and over sea at every latitude, from an
//! energy balance of each place alone: sunlight absorbed, heat sent out to space, heat carried
//! in from the rest of the planet, and the heat the surface holds.
//!
//! It is Budyko's balance with the constants of North, Cahalan and Coakley 1981 (Rev. Geophys.
//! Space Phys. 19, 91-121), read 2026-12-14, all of them fitted to Earth's northern
//! hemisphere:
//!
//! `C dT/dt = absorbed share × sunlight − (A + B T) − γ (T − planet mean)`
//!
//! The balance is linear, so each place's year is solved exactly for sunlight held steady
//! through each of [`YEAR_STEP_COUNT`] steps, and no year is run to settle it.

use std::f64::consts::FRAC_PI_2;

use super::sunlight;
use crate::climate::YEAR_PART_COUNT;
use crate::orbit::Orbit;

/// Heat sent out to space at 0 °C, in W/m²: `A` of the paper's equation 7.
const OUTGOING_AT_ZERO_C_W_PER_M2: f64 = 203.3;

/// How much more heat is sent out for each degree warmer, in W/m²/°C: `B` of equation 7.
const OUTGOING_W_PER_M2_PER_C: f64 = 2.09;

/// The paper's diffusion coefficient `D`, in W/m²/°C.
const DIFFUSION_W_PER_M2_PER_C: f64 = 0.649;

/// Heat carried in for each degree a place is colder than the planet's mean, in W/m²/°C:
/// Budyko's `γ`, which the paper says is `6 D` (worked out from it, 3.894).
const TRANSPORT_W_PER_M2_PER_C: f64 = 6.0 * DIFFUSION_W_PER_M2_PER_C;

/// The share of sunlight absorbed, as `mean + P2 × P2(sin latitude)`: the paper's equation 18.
const ABSORBED_SHARE_MEAN: f64 = 0.681;
const ABSORBED_SHARE_P2: f64 = -0.202;

/// Earth's year, in seconds, which the paper's heat capacities are counted in.
const EARTH_YEAR_S: f64 = 365.25 * 86_400.0;

/// The heat a square metre of land holds for each degree, in J/m²/°C: the paper's `0.16 B`
/// years, 1.06 × 10⁷ (worked out).
const LAND_HEAT_CAPACITY_J_PER_M2_PER_C: f64 = 0.16 * OUTGOING_W_PER_M2_PER_C * EARTH_YEAR_S;

/// The heat a square metre of sea holds for each degree, in J/m²/°C: the paper's `4.7 B`
/// years for a mixed layer of 75 m, 3.1 × 10⁸ (worked out).
const SEA_HEAT_CAPACITY_J_PER_M2_PER_C: f64 = 4.7 * OUTGOING_W_PER_M2_PER_C * EARTH_YEAR_S;

/// How many steps of steady sunlight a year is solved in, four to a part of the year. Chosen.
const YEAR_STEP_COUNT: usize = 4 * YEAR_PART_COUNT;

/// How many latitudes the years are worked out at, the two poles and every half degree
/// between. Chosen.
const LATITUDE_COUNT: usize = 361;

/// A year of temperature in its twelve parts, in °C.
pub(super) type YearCelsius = [f64; YEAR_PART_COUNT];

/// The share of sunlight a latitude absorbs.
fn absorbed_share(latitude_rad: f64) -> f64 {
    let sine = libm::sin(latitude_rad);
    ABSORBED_SHARE_MEAN + ABSORBED_SHARE_P2 * (3.0 * sine * sine - 1.0) / 2.0
}

/// The sunlight a latitude absorbs through each step of the year, in W/m².
fn absorbed_w_per_m2(axial_tilt_rad: f64, latitude_rad: f64) -> [f64; YEAR_STEP_COUNT] {
    std::array::from_fn(|step| {
        let year_fraction = (step as f64 + 0.5) / YEAR_STEP_COUNT as f64;
        let declination_rad = sunlight::declination_rad(axial_tilt_rad, year_fraction);
        absorbed_share(latitude_rad) * sunlight::day_mean_w_per_m2(latitude_rad, declination_rad)
    })
}

/// The year a surface of this heat capacity settles into under this sunlight, the same every
/// year: the mean of each part.
fn settled_year(
    absorbed_w_per_m2: &[f64; YEAR_STEP_COUNT],
    planet_mean_c: f64,
    heat_capacity_j_per_m2_per_c: f64,
    year_s: f64,
) -> YearCelsius {
    let loss_w_per_m2_per_c = OUTGOING_W_PER_M2_PER_C + TRANSPORT_W_PER_M2_PER_C;
    // Under steady sunlight a place closes on the temperature that balances it, by this share
    // of what is left each step.
    let step_s = year_s / YEAR_STEP_COUNT as f64;
    let closing = step_s * loss_w_per_m2_per_c / heat_capacity_j_per_m2_per_c;
    let kept_share = libm::exp(-closing);
    let balance_c = |step: usize| {
        (absorbed_w_per_m2[step] - OUTGOING_AT_ZERO_C_W_PER_M2
            + TRANSPORT_W_PER_M2_PER_C * planet_mean_c)
            / loss_w_per_m2_per_c
    };
    let after_step = |start_c: f64, step: usize| {
        let balance_c = balance_c(step);
        balance_c + (start_c - balance_c) * kept_share
    };
    // A year begun at nought ends at what the sunlight alone leaves, and a year begun
    // anywhere else ends that much nearer by the share a whole year keeps.
    let year_from_zero_c = (0..YEAR_STEP_COUNT).fold(0.0, after_step);
    let year_kept_share = libm::exp(-closing * YEAR_STEP_COUNT as f64);
    let mut step_start_c = year_from_zero_c / (1.0 - year_kept_share);

    let mut year = [0.0; YEAR_PART_COUNT];
    let steps_per_part = YEAR_STEP_COUNT / YEAR_PART_COUNT;
    for step in 0..YEAR_STEP_COUNT {
        let balance_c = balance_c(step);
        let step_mean_c = balance_c + (step_start_c - balance_c) * (1.0 - kept_share) / closing;
        year[step / steps_per_part] += step_mean_c / steps_per_part as f64;
        step_start_c = after_step(step_start_c, step);
    }
    year
}

/// The year of sea level temperature over land and over sea at every latitude of a planet.
pub(super) struct SeaLevelYears {
    /// From the south pole to the north, [`LATITUDE_COUNT`] of each.
    land: Vec<YearCelsius>,
    sea: Vec<YearCelsius>,
}

impl SeaLevelYears {
    pub(super) fn new(orbit: &Orbit) -> SeaLevelYears {
        let latitude_rad =
            |index: usize| (index as f64 / (LATITUDE_COUNT - 1) as f64 - 0.5) * 2.0 * FRAC_PI_2;
        let absorbed: Vec<_> = (0..LATITUDE_COUNT)
            .map(|index| absorbed_w_per_m2(orbit.axial_tilt_rad, latitude_rad(index)))
            .collect();
        // Over the planet and the year what is absorbed is what is sent out, which says the
        // mean. A belt of latitude covers ground as the cosine of its latitude.
        let (absorbed_sum, area_sum) = absorbed.iter().enumerate().fold(
            (0.0, 0.0),
            |(absorbed_sum, area_sum), (index, steps)| {
                let area = libm::cos(latitude_rad(index));
                let year_mean = steps.iter().sum::<f64>() / YEAR_STEP_COUNT as f64;
                (absorbed_sum + area * year_mean, area_sum + area)
            },
        );
        let planet_mean_c =
            (absorbed_sum / area_sum - OUTGOING_AT_ZERO_C_W_PER_M2) / OUTGOING_W_PER_M2_PER_C;
        let years = |heat_capacity: f64| {
            absorbed
                .iter()
                .map(|steps| settled_year(steps, planet_mean_c, heat_capacity, orbit.year_s))
                .collect()
        };
        SeaLevelYears {
            land: years(LAND_HEAT_CAPACITY_J_PER_M2_PER_C),
            sea: years(SEA_HEAT_CAPACITY_J_PER_M2_PER_C),
        }
    }

    /// The year at a latitude where this share of the air about it has come off the sea.
    pub(super) fn year(&self, latitude_rad: f64, sea_share: f64) -> YearCelsius {
        let place = (latitude_rad / FRAC_PI_2 / 2.0 + 0.5) * (LATITUDE_COUNT - 1) as f64;
        let place = place.clamp(0.0, (LATITUDE_COUNT - 1) as f64);
        let south = (place as usize).min(LATITUDE_COUNT - 2);
        let toward_north = place - south as f64;
        let between = |years: &[YearCelsius], part: usize| {
            years[south][part] + (years[south + 1][part] - years[south][part]) * toward_north
        };
        std::array::from_fn(|part| {
            let (land_c, sea_c) = (between(&self.land, part), between(&self.sea, part));
            land_c + (sea_c - land_c) * sea_share
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAND: f64 = 0.0;
    const SEA: f64 = 1.0;
    const MID_LATITUDE_RAD: f64 = 50.0 * FRAC_PI_2 / 90.0;

    fn swing_c(year: &YearCelsius) -> f64 {
        let warmest = year.iter().copied().fold(f64::MIN, f64::max);
        let coldest = year.iter().copied().fold(f64::MAX, f64::min);
        warmest - coldest
    }

    fn warmest_part(year: &YearCelsius) -> usize {
        (0..YEAR_PART_COUNT)
            .max_by(|&a, &b| year[a].total_cmp(&year[b]))
            .unwrap()
    }

    fn mean_c(year: &YearCelsius) -> f64 {
        year.iter().sum::<f64>() / YEAR_PART_COUNT as f64
    }

    #[test]
    fn an_upright_planet_has_no_seasons() {
        let upright = Orbit {
            axial_tilt_rad: 0.0,
            ..Orbit::EARTH
        };
        let year = SeaLevelYears::new(&upright).year(MID_LATITUDE_RAD, LAND);
        assert!(swing_c(&year) < 1e-9, "{year:?}");
    }

    #[test]
    fn more_tilt_swings_the_year_wider() {
        let tilted = |axial_tilt_rad: f64| {
            let orbit = Orbit {
                axial_tilt_rad,
                ..Orbit::EARTH
            };
            swing_c(&SeaLevelYears::new(&orbit).year(MID_LATITUDE_RAD, LAND))
        };
        assert!(tilted(0.6) > tilted(0.3) && tilted(0.3) > tilted(0.1));
    }

    #[test]
    fn the_south_has_its_summer_in_the_norths_winter() {
        let years = SeaLevelYears::new(&Orbit::EARTH);
        let north = years.year(MID_LATITUDE_RAD, LAND);
        let south = years.year(-MID_LATITUDE_RAD, LAND);
        let half_year = YEAR_PART_COUNT / 2;
        for part in 0..YEAR_PART_COUNT {
            let opposite = (part + half_year) % YEAR_PART_COUNT;
            assert!((north[part] - south[opposite]).abs() < 1e-6, "part {part}");
        }
        // The year's parts are counted from the northern winter solstice.
        assert!((half_year..YEAR_PART_COUNT).contains(&warmest_part(&north)));
    }

    #[test]
    fn the_sea_swings_less_than_the_land_and_turns_warm_later() {
        let years = SeaLevelYears::new(&Orbit::EARTH);
        let land = years.year(MID_LATITUDE_RAD, LAND);
        let sea = years.year(MID_LATITUDE_RAD, SEA);
        assert!(swing_c(&sea) < swing_c(&land) / 2.0);
        assert!(warmest_part(&sea) > warmest_part(&land));
        let coast = years.year(MID_LATITUDE_RAD, 0.5);
        assert!(swing_c(&coast) < swing_c(&land) && swing_c(&coast) > swing_c(&sea));
    }

    #[test]
    fn a_longer_year_swings_the_land_wider() {
        let long_year = Orbit {
            year_s: 4.0 * Orbit::EARTH.year_s,
            ..Orbit::EARTH
        };
        let long = SeaLevelYears::new(&long_year).year(MID_LATITUDE_RAD, LAND);
        let earth = SeaLevelYears::new(&Orbit::EARTH).year(MID_LATITUDE_RAD, LAND);
        assert!(swing_c(&long) > swing_c(&earth));
    }

    #[test]
    fn the_equator_is_warm_and_the_poles_cold_as_earths_are() {
        let years = SeaLevelYears::new(&Orbit::EARTH);
        let equator_c = mean_c(&years.year(0.0, SEA));
        let pole_c = mean_c(&years.year(FRAC_PI_2, SEA));
        assert!((20.0..35.0).contains(&equator_c), "equator {equator_c}");
        assert!((-30.0..0.0).contains(&pole_c), "pole {pole_c}");
    }
}
