//! How fast the test planet's land is wearing and how much it has lost, from how steep it is.
//!
//! The rate is Montgomery and Brandon 2002, "Topographic controls on erosion rates in
//! tectonically active mountain ranges", Earth and Planetary Science Letters 201, equation 1:
//! `E = E0 + K S / (1 − (S / Sc)²)`, with the values its Figure 1 fits to the Olympic
//! Mountains. The paper gives its slopes in degrees and does not say what `S` is in the
//! equation; taken as the slope's tangent the curve passes through the figure's, 0.71 mm a
//! year at 30° (worked out), and taken as degrees it does not.
//!
//! The paper's slope is the mean of a 10 m map's slopes over 10 km. The slope here is that of
//! the noise, which has no valleys cut in it, so it stands lower than a mapped range's would
//! and the rates are slow ones.

use crate::test_planet::round_to_step;

/// The paper's `E0`, the wearing of level ground by weathering alone: 0.05 mm a year.
const LEVEL_RATE_M_PER_MY: f64 = 50.0;

/// The paper's `K`: 0.6 mm a year.
const RATE_PER_SLOPE_M_PER_MY: f64 = 600.0;

/// The paper's `Sc`, the slope no hillside stands steeper than: 40°.
const LIMITING_SLOPE_DEG: f64 = 40.0;

/// The steepest mean slope among the points the paper fits, read off its Figure 1. Steeper
/// ground wears as this does: the law runs off to no end at the limiting slope, past anything
/// it was fitted to.
const MAX_FITTED_SLOPE_DEG: f64 = 33.0;

/// How long the land has stood bare, in millions of years. A guess, and the one length of time
/// the whole planet's wear is counted over.
const BARE_MY: f64 = 15.0;

/// The step a rate is rounded to before it is stored, in metres a million years, and the step
/// a thickness worn off is: coarse enough that neighbouring columns store the same bytes.
const STORED_STEP: f64 = 1.0;

/// How fast ground this steep is wearing, in metres a million years. The slope is metres up a
/// metre along.
pub(super) fn erosion_rate_m_per_my(slope: f64) -> f64 {
    let slope = slope.min(MAX_FITTED_SLOPE_DEG.to_radians().tan());
    let fraction_of_limit = slope / LIMITING_SLOPE_DEG.to_radians().tan();
    LEVEL_RATE_M_PER_MY
        + RATE_PER_SLOPE_M_PER_MY * slope / (1.0 - fraction_of_limit * fraction_of_limit)
}

/// How a column's top is wearing, as it is stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wear {
    pub erosion_rate_m_per_my: f32,
    pub eroded_thickness_m: f32,
}

/// The wear of ground this steep: under the sea none, as ground being built up, and on land
/// [`erosion_rate_m_per_my`] for as long as the land has stood bare.
pub(super) fn wear(slope: f64, is_under_sea: bool) -> Wear {
    if is_under_sea {
        return Wear {
            erosion_rate_m_per_my: 0.0,
            eroded_thickness_m: 0.0,
        };
    }
    let erosion_rate_m_per_my = round_to_step(erosion_rate_m_per_my(slope), STORED_STEP);
    Wear {
        erosion_rate_m_per_my,
        eroded_thickness_m: round_to_step(f64::from(erosion_rate_m_per_my) * BARE_MY, STORED_STEP),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MM_PER_YEAR: f64 = 1_000.0;

    #[test]
    fn ground_at_30_degrees_wears_as_fast_as_the_papers_figure_1_draws() {
        let rate_mm_per_year = erosion_rate_m_per_my(30f64.to_radians().tan()) / MM_PER_YEAR;
        assert!(
            (0.65..0.75).contains(&rate_mm_per_year),
            "{rate_mm_per_year} mm a year"
        );
    }

    #[test]
    fn level_ground_wears_by_weathering_alone_and_steeper_ground_faster() {
        assert_eq!(erosion_rate_m_per_my(0.0), LEVEL_RATE_M_PER_MY);
        let rates: Vec<f64> = [0.0, 0.1, 0.3, 0.6].map(erosion_rate_m_per_my).to_vec();
        assert!(rates.windows(2).all(|pair| pair[0] < pair[1]), "{rates:?}");
    }

    #[test]
    fn ground_steeper_than_any_fitted_wears_as_the_steepest_fitted_and_not_without_end() {
        let steepest_fitted = erosion_rate_m_per_my(MAX_FITTED_SLOPE_DEG.to_radians().tan());
        for slope_deg in [35.0, 40.0, 60.0, 89.0f64] {
            assert_eq!(
                erosion_rate_m_per_my(slope_deg.to_radians().tan()),
                steepest_fitted
            );
        }
    }

    #[test]
    fn land_has_lost_its_rate_over_the_time_it_stood_bare_and_the_sea_floor_nothing() {
        let land = wear(0.2, false);
        assert!(land.erosion_rate_m_per_my > 0.0);
        assert_eq!(
            f64::from(land.eroded_thickness_m),
            f64::from(land.erosion_rate_m_per_my) * BARE_MY
        );
        let sea_floor = wear(0.2, true);
        assert_eq!(
            (
                sea_floor.erosion_rate_m_per_my,
                sea_floor.eroded_thickness_m
            ),
            (0.0, 0.0)
        );
    }
}
