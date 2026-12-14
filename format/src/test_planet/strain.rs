//! How far the test planet's older rock was squeezed or stretched when its broad ground was
//! built.
//!
//! The broad ground, the noise's widest layers, is taken as what one squeeze built, with each
//! column floating on the mantle by a root of its own: a column standing `H` over nought has
//! crust thicker by `H ρm / (ρm − ρc)` than one standing at nought, and rock squeezed one way
//! thickens as many times as it shortens. This is loose. The plate's bend says a small
//! planet's ground is held by the plate's stiffness and not by a root.

use glam::DVec3;

use crate::columns::Strain;
use crate::material::Event;
use crate::test_planet::{
    CRUST_DENSITY_KG_PER_M3, MANTLE_DENSITY_KG_PER_M3, round_to_step, stored_axis,
};

/// How many of the ground's layers, from the widest, the squeeze is taken to have built.
pub(super) const BROAD_LAYER_COUNT: u32 = 2;

/// How thick the crust is under ground standing at nought. Remembered as about the mean of
/// Earth's continents.
const CRUST_THICKNESS_M: f64 = 35_000.0;

/// The step a strain is rounded to before it is stored, coarse enough that neighbouring
/// columns store the same bytes.
const STORED_STEP: f64 = 0.01;

/// The strain of a stratum never squeezed or stretched, whose axis nothing reads.
pub(super) const UNSTRAINED: Strain = Strain {
    log_shortening_along: 0.0,
    log_shortening_across: 0.0,
    axis: [0.0; 3],
};

/// The strain of rock that was there when the broad ground was built, where that ground
/// stands this high and slopes this way, as it is stored: shortened up the slope where the
/// ground stands over nought and stretched up the slope where it lies under.
pub(super) fn strain(direction: DVec3, broad_elevation_m: f64, broad_slope: DVec3) -> Strain {
    let root_and_height_m = broad_elevation_m * MANTLE_DENSITY_KG_PER_M3
        / (MANTLE_DENSITY_KG_PER_M3 - CRUST_DENSITY_KG_PER_M3);
    let log_shortening_uphill = round_to_step(
        (1.0 + root_and_height_m / CRUST_THICKNESS_M).ln(),
        STORED_STEP,
    );
    let uphill = broad_slope
        .try_normalize()
        .unwrap_or_else(|| direction.any_orthonormal_vector());
    if log_shortening_uphill > 0.0 {
        Strain {
            log_shortening_along: log_shortening_uphill,
            log_shortening_across: 0.0,
            axis: stored_axis(uphill),
        }
    } else if log_shortening_uphill < 0.0 {
        // A strain's axis is the way the rock was shortened most, which for rock stretched up
        // the slope and left alone across it is across.
        Strain {
            log_shortening_along: 0.0,
            log_shortening_across: log_shortening_uphill,
            axis: stored_axis(direction.cross(uphill)),
        }
    } else {
        UNSTRAINED
    }
}

/// What a strain says happened to its rock.
pub(super) fn event(strain: Strain) -> Event {
    if strain.log_shortening_along > 0.0 {
        Event::Folded
    } else if strain.log_shortening_across < 0.0 {
        Event::Stretched
    } else {
        Event::Nothing
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UP: DVec3 = DVec3::Z;
    const UPHILL: DVec3 = DVec3::X;

    fn axis(strain: Strain) -> DVec3 {
        DVec3::from(strain.axis.map(f64::from))
    }

    #[test]
    fn rock_under_high_broad_ground_was_shortened_up_the_slope_and_folded() {
        let strain = strain(UP, 3_000.0, UPHILL * 0.02);
        assert!(strain.log_shortening_along > 0.0, "{strain:?}");
        assert_eq!(strain.log_shortening_across, 0.0);
        assert!(axis(strain).dot(UPHILL).abs() > 0.99, "{strain:?}");
        assert_eq!(event(strain), Event::Folded);
    }

    #[test]
    fn higher_broad_ground_was_shortened_more() {
        let shortening = |elevation_m: f64| strain(UP, elevation_m, UPHILL).log_shortening_along;
        assert!(shortening(1_000.0) < shortening(2_000.0));
        assert!(shortening(2_000.0) < shortening(3_500.0));
    }

    #[test]
    fn rock_under_low_broad_ground_was_stretched_up_the_slope_and_its_axis_lies_across() {
        let strain = strain(UP, -3_000.0, UPHILL * 0.02);
        assert_eq!(strain.log_shortening_along, 0.0);
        assert!(strain.log_shortening_across < 0.0, "{strain:?}");
        assert!(axis(strain).dot(UPHILL).abs() < 0.01, "{strain:?}");
        assert!(axis(strain).dot(UP).abs() < 0.01, "{strain:?}");
        assert_eq!(event(strain), Event::Stretched);
    }

    #[test]
    fn rock_under_broad_ground_at_nought_was_not_strained() {
        let strain = strain(UP, 0.0, UPHILL * 0.02);
        assert_eq!(strain, UNSTRAINED);
        assert_eq!(event(strain), Event::Nothing);
    }

    #[test]
    fn level_broad_ground_still_has_an_axis_lying_in_the_ground() {
        let strain = strain(UP, 3_000.0, DVec3::ZERO);
        assert!(axis(strain).length() > 0.9 && axis(strain).dot(UP).abs() < 0.01);
    }
}
