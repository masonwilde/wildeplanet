//! How much sunlight reaches the top of the air over a latitude on a day of the year, from the
//! planet's tilt alone. The orbit is a circle and the day short beside the year.

use std::f64::consts::{PI, TAU};

/// How strong the star's light is at the planet, in watts a square metre facing it: the Sun's
/// at Earth (remembered, the value in use since 2011).
pub(super) const STAR_W_PER_M2: f64 = 1_361.0;

/// How far north of the equator the sun stands overhead, this fraction of a year after the
/// northern winter solstice.
pub(super) fn declination_rad(axial_tilt_rad: f64, year_fraction: f64) -> f64 {
    libm::asin(-libm::sin(axial_tilt_rad) * libm::cos(TAU * year_fraction))
}

/// The day's mean sunlight on level ground at the top of the air, in watts a square metre,
/// nought through a polar night.
pub(super) fn day_mean_w_per_m2(latitude_rad: f64, declination_rad: f64) -> f64 {
    let noon_part = libm::sin(latitude_rad) * libm::sin(declination_rad);
    let turning_part = libm::cos(latitude_rad) * libm::cos(declination_rad);
    // The sun is up for the half day angle either side of noon: none of the day where the
    // noon part cannot lift it over the horizon, all of it where nothing takes it under.
    let half_day_rad = if -noon_part >= turning_part {
        0.0
    } else if noon_part >= turning_part {
        PI
    } else {
        libm::acos(-noon_part / turning_part)
    };
    STAR_W_PER_M2 / PI * (half_day_rad * noon_part + turning_part * libm::sin(half_day_rad))
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use super::*;
    use crate::orbit::Orbit;

    const TILT_RAD: f64 = Orbit::EARTH.axial_tilt_rad;

    #[test]
    fn the_sun_stands_south_at_the_northern_winter_solstice_and_north_half_a_year_on() {
        assert!((declination_rad(TILT_RAD, 0.0) + TILT_RAD).abs() < 1e-12);
        assert!((declination_rad(TILT_RAD, 0.5) - TILT_RAD).abs() < 1e-12);
        assert!(declination_rad(TILT_RAD, 0.25).abs() < 1e-12);
        assert_eq!(declination_rad(0.0, 0.3), 0.0);
    }

    #[test]
    fn the_pole_is_dark_in_its_winter_and_lit_all_day_in_its_summer() {
        let north_pole = FRAC_PI_2 - 1e-9;
        assert_eq!(day_mean_w_per_m2(north_pole, -TILT_RAD), 0.0);
        let summer = day_mean_w_per_m2(north_pole, TILT_RAD);
        let whole_day_of_sun = STAR_W_PER_M2 * libm::sin(TILT_RAD);
        assert!((summer - whole_day_of_sun).abs() < 1e-3, "{summer}");
    }

    #[test]
    fn the_equator_at_an_equinox_gets_the_star_over_pi_and_each_side_of_it_the_same() {
        let equator = day_mean_w_per_m2(0.0, 0.0);
        assert!((equator - STAR_W_PER_M2 / PI).abs() < 1e-9, "{equator}");
        let (north, south) = (day_mean_w_per_m2(0.7, 0.0), day_mean_w_per_m2(-0.7, 0.0));
        assert!((north - south).abs() < 1e-9 && north < equator);
    }

    #[test]
    fn summer_is_the_hemisphere_the_sun_stands_over() {
        let north = day_mean_w_per_m2(0.8, TILT_RAD);
        let south = day_mean_w_per_m2(-0.8, TILT_RAD);
        assert!(north > south, "{north} north, {south} south");
    }
}
