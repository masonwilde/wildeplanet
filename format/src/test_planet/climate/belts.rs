//! The belts the air turns over in, by latitude: a tropical cell either side of the rain belt,
//! rising there and sinking at its edge, then westerlies to a polar front, then polar
//! easterlies. Each belt says which way the wind at the ground blows and whether air rises.
//!
//! How wide the tropical cell is comes from how fast the planet turns, by Held and Hou 1980
//! (J. Atmos. Sci. 37, 515-533). The paper was not reached: the formula and Earth's numbers
//! are from lecture notes that follow it (van Delden, Utrecht, Atmospheric Dynamics chapter 8,
//! and Smith, Munich, Tropical Meteorology chapter 5, read 2026-12-14). It is worked out at
//! Earth's size whatever the planet's, so a small planet keeps Earth's belts.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use crate::orbit::Orbit;

/// Earth's radius and the pull of its gravity, which the belts are worked out with on a
/// planet of any size.
pub(super) const EARTH_RADIUS_M: f64 = 6.371e6;
const EARTH_GRAVITY_M_PER_S2: f64 = 9.81;

/// How high the tropical cell reaches, in metres (Smith's notes).
const CELL_HEIGHT_M: f64 = 12_000.0;

/// How much warmer the equator would be than the pole were no heat carried, as a share of
/// the mean: 40 K of 255 K (Smith's notes).
const EQUATOR_TO_POLE_SHARE: f64 = 40.0 / 255.0;

/// How far from the equator the rain belt may follow the warmth, as a share of the tropical
/// cell's width. A guess.
const RAIN_BELT_REACH_SHARE: f64 = 0.5;

/// How strongly air rises at a polar front beside the rain belt's one, and sinks at a pole
/// beside the tropical cell's edge. A guess.
const FRONT_RISE: f64 = 0.5;

/// The fastest wind at the ground in each belt, toward the east and toward the pole, in
/// metres a second. Guesses at Earth's.
const TRADES_M_PER_S: Wind = Wind {
    east: -6.0,
    poleward: -2.0,
};
const WESTERLIES_M_PER_S: Wind = Wind {
    east: 6.0,
    poleward: 1.5,
};
const POLAR_EASTERLIES_M_PER_S: Wind = Wind {
    east: -3.0,
    poleward: -1.0,
};

/// A wind at the ground, in metres a second.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Wind {
    east: f64,
    poleward: f64,
}

/// The air over a latitude: its wind at the ground toward the east and the north, in metres
/// a second, and how strongly it rises, from 1 in the rain belt to −1 where the tropical
/// cell sinks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Air {
    pub(super) east_m_per_s: f64,
    pub(super) north_m_per_s: f64,
    pub(super) rise: f64,
}

/// How far from the equator the tropical cell reaches on a planet turning this fast, in
/// radians, a quarter turn at most. Earth's comes to 21.6° (worked out), narrower than the 30°
/// seen, as the theory is known to be.
pub(super) fn tropical_cell_width_rad(orbit: &Orbit) -> f64 {
    // The planet turns once more against the stars each year than it has days.
    let turn_rad_per_s = TAU / orbit.day_s + TAU / orbit.year_s;
    let rim_speed_m_per_s = turn_rad_per_s * EARTH_RADIUS_M;
    let width_rad = (5.0 / 3.0 * EARTH_GRAVITY_M_PER_S2 * CELL_HEIGHT_M * EQUATOR_TO_POLE_SHARE)
        .sqrt()
        / rim_speed_m_per_s;
    width_rad.min(FRAC_PI_2)
}

/// The belts of one part of the year.
#[derive(Clone, Copy, Debug)]
pub(super) struct Belts {
    rain_belt_latitude_rad: f64,
    tropical_cell_width_rad: f64,
}

impl Belts {
    /// The belts about a rain belt that follows the warmest latitude as far as it may.
    pub(super) fn new(warmest_latitude_rad: f64, tropical_cell_width_rad: f64) -> Belts {
        let reach_rad = RAIN_BELT_REACH_SHARE * tropical_cell_width_rad;
        Belts {
            rain_belt_latitude_rad: warmest_latitude_rad.clamp(-reach_rad, reach_rad),
            tropical_cell_width_rad,
        }
    }

    pub(super) fn air(&self, latitude_rad: f64) -> Air {
        let north_of_rain_belt = latitude_rad >= self.rain_belt_latitude_rad;
        let poleward_sign = if north_of_rain_belt { 1.0 } else { -1.0 };
        let from_rain_belt_rad = poleward_sign * (latitude_rad - self.rain_belt_latitude_rad);
        let pole_rad = FRAC_PI_2 - poleward_sign * self.rain_belt_latitude_rad;
        let cell_edge_rad = self.tropical_cell_width_rad.min(pole_rad);
        let front_rad = (cell_edge_rad + pole_rad) / 2.0;

        // Each belt runs from one line to the next: the wind is strongest midway and still at
        // both, and the rise goes smoothly from the one line's to the other's.
        let (start_rad, end_rad, wind, start_rise, end_rise) = if from_rain_belt_rad < cell_edge_rad
        {
            (0.0, cell_edge_rad, TRADES_M_PER_S, 1.0, -1.0)
        } else if from_rain_belt_rad < front_rad {
            (
                cell_edge_rad,
                front_rad,
                WESTERLIES_M_PER_S,
                -1.0,
                FRONT_RISE,
            )
        } else {
            (
                front_rad,
                pole_rad,
                POLAR_EASTERLIES_M_PER_S,
                FRONT_RISE,
                -FRONT_RISE,
            )
        };
        let across = if end_rad > start_rad {
            ((from_rain_belt_rad - start_rad) / (end_rad - start_rad)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let strength = libm::sin(PI * across);
        let toward_end = (1.0 - libm::cos(PI * across)) / 2.0;
        Air {
            east_m_per_s: wind.east * strength,
            north_m_per_s: poleward_sign * wind.poleward * strength,
            rise: start_rise + (end_rise - start_rise) * toward_end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn degrees(rad: f64) -> f64 {
        rad.to_degrees()
    }

    #[test]
    fn a_planet_turning_faster_has_a_narrower_tropical_cell() {
        let short_day = Orbit {
            day_s: Orbit::EARTH.day_s / 2.0,
            ..Orbit::EARTH
        };
        let earth = tropical_cell_width_rad(&Orbit::EARTH);
        assert!(tropical_cell_width_rad(&short_day) < earth);
        assert!((15.0..35.0).contains(&degrees(earth)), "{}", degrees(earth));
    }

    #[test]
    fn a_planet_hardly_turning_has_one_cell_to_each_pole() {
        let slow = Orbit {
            day_s: 40.0 * Orbit::EARTH.day_s,
            ..Orbit::EARTH
        };
        assert_eq!(tropical_cell_width_rad(&slow), FRAC_PI_2);
        let belts = Belts::new(0.0, FRAC_PI_2);
        for latitude_deg in [-80.0_f64, -40.0, 40.0, 80.0] {
            let air = belts.air(latitude_deg.to_radians());
            assert!(air.east_m_per_s < 0.0, "{latitude_deg}°: {air:?}");
        }
    }

    #[test]
    fn air_rises_in_the_rain_belt_and_sinks_at_the_tropical_cells_edge() {
        let width_rad = tropical_cell_width_rad(&Orbit::EARTH);
        let rain_belt_rad = 0.1;
        let belts = Belts::new(rain_belt_rad, width_rad);
        assert_eq!(belts.air(rain_belt_rad).rise, 1.0);
        for edge_rad in [rain_belt_rad + width_rad, rain_belt_rad - width_rad] {
            let rise = belts.air(edge_rad).rise;
            assert!(
                (rise + 1.0).abs() < 1e-9,
                "{rise} at {}°",
                degrees(edge_rad)
            );
        }
        assert!(belts.air(FRAC_PI_2).rise < 0.0);
    }

    #[test]
    fn trades_blow_from_the_east_toward_the_rain_belt_and_westerlies_toward_the_pole() {
        let width_rad = tropical_cell_width_rad(&Orbit::EARTH);
        let belts = Belts::new(0.0, width_rad);
        for sign in [1.0, -1.0] {
            let trades = belts.air(sign * width_rad / 2.0);
            assert!(trades.east_m_per_s < 0.0 && sign * trades.north_m_per_s < 0.0);
            let westerlies = belts.air(sign * (width_rad + 0.2));
            assert!(westerlies.east_m_per_s > 0.0 && sign * westerlies.north_m_per_s > 0.0);
        }
    }

    #[test]
    fn the_rain_belt_follows_the_warmth_only_part_of_the_way() {
        let width_rad = tropical_cell_width_rad(&Orbit::EARTH);
        let near = Belts::new(0.05, width_rad);
        let far = Belts::new(1.0, width_rad);
        assert_eq!(near.rain_belt_latitude_rad, 0.05);
        assert_eq!(
            far.rain_belt_latitude_rad,
            RAIN_BELT_REACH_SHARE * width_rad
        );
    }
}
