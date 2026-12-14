//! How the test planet's plate is bent under the weight of its ground.
//!
//! The plate is a thin elastic sheet floating on the mantle, flat and without end: a planet's
//! roundness and the sea's weight are left out. Ground swinging up and down over a wavelength
//! `λ` sags the plate under it by the fraction `1 / (1 + D k⁴ / (Δρ g))` of what a column
//! floating alone would sink, `k = 2π / λ`, `D = E T³ / (12 (1 − ν²))` (Turcotte and Schubert,
//! Geodynamics, the bending of a plate under a periodic load, remembered and not read for
//! this). Each layer of the ground's noise is sagged by its own fraction, and the bend is the
//! curvature of the sags together.

use std::f64::consts::{FRAC_PI_2, TAU};

use glam::{DMat3, DVec3};

use super::relief::Layer;
use crate::columns::Bend;
use crate::test_planet::{
    CRUST_DENSITY_KG_PER_M3, EARTH_GRAVITY_M_PER_S2, MANTLE_DENSITY_KG_PER_M3, round_to_figures,
    stored_axis,
};

/// How thick the part of the plate that holds a load by its stiffness is. A guess.
const ELASTIC_THICKNESS_M: f64 = 25_000.0;

/// Rock's stiffness under a pull, and how much it thins sideways as it is stretched.
/// Remembered as the values Turcotte and Schubert work their examples with.
const YOUNGS_MODULUS_PA: f64 = 70.0e9;
const POISSONS_RATIO: f64 = 0.25;

/// How many figures of a curvature are stored, few enough that neighbouring columns store the
/// same bytes.
const STORED_FIGURES: i32 = 2;

/// The fraction of a floating column's sinking that the plate sags under ground swinging over
/// this wavelength.
fn sag_fraction(wavelength_m: f64) -> f64 {
    let stiffness_n_m = YOUNGS_MODULUS_PA * ELASTIC_THICKNESS_M.powi(3)
        / (12.0 * (1.0 - POISSONS_RATIO * POISSONS_RATIO));
    let buoyancy_n_per_m3 =
        (MANTLE_DENSITY_KG_PER_M3 - CRUST_DENSITY_KG_PER_M3) * EARTH_GRAVITY_M_PER_S2;
    let wavenumber_per_m = TAU / wavelength_m;
    1.0 / (1.0 + stiffness_n_m * wavenumber_per_m.powi(4) / buoyancy_n_per_m3)
}

/// How far down a floating column sinks for each metre of ground standing on it.
fn floating_sag_per_m() -> f64 {
    CRUST_DENSITY_KG_PER_M3 / (MANTLE_DENSITY_KG_PER_M3 - CRUST_DENSITY_KG_PER_M3)
}

/// The bend of the plate under these layers of ground in a direction from the planet's centre,
/// as it is stored.
pub(super) fn bend(direction: DVec3, layers: &[Layer]) -> Bend {
    // The plate goes down where the ground stands high, so the plate's height curves as the
    // ground's does with the sign turned.
    let plate_curvature_per_m: DMat3 = layers
        .iter()
        .map(|layer| {
            layer.curvature_per_m * (-sag_fraction(layer.wavelength_m) * floating_sag_per_m())
        })
        .sum();
    sharper_first(plate_curvature_per_m, direction)
}

/// The bend of a plate whose height over the ground has these second derivatives along the
/// ground: its two curvatures, the sharper first with its direction as the axis.
fn sharper_first(height_curvature_per_m: DMat3, direction: DVec3) -> Bend {
    let (one, other) = direction.any_orthonormal_pair();
    let along_one = one.dot(height_curvature_per_m * one);
    let along_other = other.dot(height_curvature_per_m * other);
    let twist = one.dot(height_curvature_per_m * other);
    let mean = (along_one + along_other) / 2.0;
    let half_spread = ((along_one - along_other) / 2.0).hypot(twist);
    let greatest_angle_rad = 0.5 * (2.0 * twist).atan2(along_one - along_other);
    let (greatest, least) = (mean + half_spread, mean - half_spread);
    let (sharper, other_way, angle_rad) = if greatest.abs() >= least.abs() {
        (greatest, least, greatest_angle_rad)
    } else {
        (least, greatest, greatest_angle_rad + FRAC_PI_2)
    };
    // A height curving upward is a sag, which a bend counts as less than nought.
    Bend {
        curvature_along_per_m: round_to_figures(-sharper, STORED_FIGURES),
        curvature_across_per_m: round_to_figures(-other_way, STORED_FIGURES),
        axis: stored_axis(one * angle_rad.cos() + other * angle_rad.sin()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outer_product(one: DVec3, other: DVec3) -> DMat3 {
        DMat3::from_cols(one * other.x, one * other.y, one * other.z)
    }

    fn axis(bend: Bend) -> DVec3 {
        DVec3::from(bend.axis.map(f64::from))
    }

    #[test]
    fn wide_ground_sinks_as_a_floating_column_and_narrow_ground_is_held_up_by_the_plate() {
        assert!(sag_fraction(5_000_000.0) > 0.99);
        assert!(sag_fraction(50_000.0) < 0.01);
        let fractions = [50_000.0, 200_000.0, 400_000.0, 1_000_000.0].map(sag_fraction);
        assert!(fractions.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn a_trough_is_a_sag_along_the_way_across_it_and_no_bend_along_it() {
        let across_trough = DVec3::new(1.0, 2.0, 0.0).normalize();
        let trough = outer_product(across_trough, across_trough) * 3.0e-8;
        let bend = sharper_first(trough, DVec3::Z);
        assert!(bend.curvature_along_per_m < 0.0, "{bend:?}");
        assert_eq!(bend.curvature_across_per_m, 0.0);
        assert!(axis(bend).dot(across_trough).abs() > 0.99, "{bend:?}");
    }

    #[test]
    fn a_ridge_crossing_a_gentler_sag_is_an_arch_along_its_axis_and_a_sag_across() {
        let across_ridge = DVec3::new(0.0, 1.0, 1.0).normalize();
        let along_ridge = DVec3::X.cross(across_ridge);
        let saddle = outer_product(across_ridge, across_ridge) * -5.0e-8
            + outer_product(along_ridge, along_ridge) * 1.0e-8;
        let bend = sharper_first(saddle, DVec3::X);
        assert!(bend.curvature_along_per_m > 0.0 && bend.curvature_across_per_m < 0.0);
        assert!(bend.curvature_along_per_m.abs() > bend.curvature_across_per_m.abs());
        assert!(axis(bend).dot(across_ridge).abs() > 0.99, "{bend:?}");
    }

    #[test]
    fn the_plate_sags_under_a_height_of_the_ground_and_more_under_a_wider_one() {
        let direction = DVec3::Y;
        let along_ground = DMat3::IDENTITY - outer_product(direction, direction);
        let height = |wavelength_m: f64| Layer {
            wavelength_m,
            slope: DVec3::ZERO,
            curvature_per_m: along_ground * -1.0e-8,
        };
        let under_narrow = bend(direction, &[height(100_000.0)]);
        let under_wide = bend(direction, &[height(1_000_000.0)]);
        assert!(under_narrow.curvature_along_per_m < 0.0, "{under_narrow:?}");
        assert!(under_wide.curvature_along_per_m < under_narrow.curvature_along_per_m);
    }
}
