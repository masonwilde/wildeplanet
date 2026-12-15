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
//!
//! So that high ground wears as mountains do, it is taken to be cut by valleys a set fraction
//! of its height deep ([`VALLEY_DEPTH_FRACTION`], a knob), and to wear by the paper's
//! equation 2, the same law in the relief `R` of the ground about a place:
//! `E = E0 + K R / (1 − (R / Rc)²)`. A place wears by whichever law is the faster.

use crate::test_planet::round_to_step;

/// The paper's `E0` in equation 1, the wearing of level ground by weathering alone: the least
/// of the 0.016 to 0.059 mm a year it reports, so that plains keep a deep soil.
const LEVEL_RATE_M_PER_MY: f64 = 16.0;

/// How deep the valleys the noise does not have are taken to be, as a fraction of the
/// ground's height over the sea. A guess, and the knob that sets how high the bare rock
/// starts: at 0.2 about 1,500 m up (worked out).
const VALLEY_DEPTH_FRACTION: f64 = 0.2;

/// The paper's equation 2: `E0` 0.01 mm a year, `K` 0.00025 mm a year for a metre of relief,
/// and `Rc`, the relief no ground stands past, 1,500 m.
const LEVEL_RELIEF_RATE_M_PER_MY: f64 = 10.0;
const RATE_PER_RELIEF_M_PER_MY_PER_M: f64 = 0.25;
const LIMITING_RELIEF_M: f64 = 1_500.0;

/// The most of the limiting relief that ground is taken to have. A guess: the law runs off to
/// no end at the limit.
const MAX_FRACTION_OF_LIMITING_RELIEF: f64 = 0.9;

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

/// How fast ground this steep is wearing by its slope alone, in metres a million years.
fn slope_rate_m_per_my(slope: f64) -> f64 {
    let slope = slope.min(MAX_FITTED_SLOPE_DEG.to_radians().tan());
    let fraction_of_limit = slope / LIMITING_SLOPE_DEG.to_radians().tan();
    LEVEL_RATE_M_PER_MY
        + RATE_PER_SLOPE_M_PER_MY * slope / (1.0 - fraction_of_limit * fraction_of_limit)
}

/// How fast ground this high over the sea is wearing by the valleys it is taken to be cut by,
/// in metres a million years.
fn relief_rate_m_per_my(height_m: f64) -> f64 {
    let relief_m = (VALLEY_DEPTH_FRACTION * height_m.max(0.0))
        .min(MAX_FRACTION_OF_LIMITING_RELIEF * LIMITING_RELIEF_M);
    let fraction_of_limit = relief_m / LIMITING_RELIEF_M;
    LEVEL_RELIEF_RATE_M_PER_MY
        + RATE_PER_RELIEF_M_PER_MY_PER_M * relief_m / (1.0 - fraction_of_limit * fraction_of_limit)
}

/// How fast ground this steep and this high over the sea is wearing, in metres a million
/// years: by its slope or by its height, whichever is the faster. The slope is metres up a
/// metre along.
pub(super) fn erosion_rate_m_per_my(slope: f64, height_m: f64) -> f64 {
    slope_rate_m_per_my(slope).max(relief_rate_m_per_my(height_m))
}

/// How a column's top is wearing, as it is stored.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Wear {
    pub erosion_rate_m_per_my: f32,
    pub eroded_thickness_m: f32,
}

/// The wear of ground this steep and this high: under the sea none, as ground being built up,
/// and on land [`erosion_rate_m_per_my`] for as long as the land has stood bare.
pub(super) fn wear(slope: f64, height_m: f64, is_under_sea: bool) -> Wear {
    if is_under_sea {
        return Wear {
            erosion_rate_m_per_my: 0.0,
            eroded_thickness_m: 0.0,
        };
    }
    let erosion_rate_m_per_my = round_to_step(erosion_rate_m_per_my(slope, height_m), STORED_STEP);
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
        let rate_mm_per_year = slope_rate_m_per_my(30f64.to_radians().tan()) / MM_PER_YEAR;
        assert!(
            (0.65..0.75).contains(&rate_mm_per_year),
            "{rate_mm_per_year} mm a year"
        );
    }

    #[test]
    fn level_ground_by_the_sea_wears_by_weathering_alone_and_steeper_ground_faster() {
        assert_eq!(erosion_rate_m_per_my(0.0, 0.0), LEVEL_RATE_M_PER_MY);
        let rates: Vec<f64> = [0.0, 0.1, 0.3, 0.6]
            .map(|slope| erosion_rate_m_per_my(slope, 0.0))
            .to_vec();
        assert!(rates.windows(2).all(|pair| pair[0] < pair[1]), "{rates:?}");
    }

    #[test]
    fn level_ground_wears_faster_the_higher_it_stands_and_not_without_end() {
        let rates: Vec<f64> = [500.0, 1_500.0, 3_000.0, 6_000.0]
            .map(|height_m| erosion_rate_m_per_my(0.0, height_m))
            .to_vec();
        assert!(rates.windows(2).all(|pair| pair[0] < pair[1]), "{rates:?}");
        assert!(rates[0] > LEVEL_RATE_M_PER_MY);
        assert_eq!(
            erosion_rate_m_per_my(0.0, 1e5),
            erosion_rate_m_per_my(0.0, 1e6)
        );
    }

    #[test]
    fn steep_low_ground_wears_by_its_slope_and_not_slower_for_being_low() {
        assert_eq!(erosion_rate_m_per_my(0.3, 100.0), slope_rate_m_per_my(0.3));
    }

    #[test]
    fn ground_steeper_than_any_fitted_wears_as_the_steepest_fitted_and_not_without_end() {
        let steepest_fitted = slope_rate_m_per_my(MAX_FITTED_SLOPE_DEG.to_radians().tan());
        for slope_deg in [35.0, 40.0, 60.0, 89.0f64] {
            assert_eq!(
                slope_rate_m_per_my(slope_deg.to_radians().tan()),
                steepest_fitted
            );
        }
    }

    #[test]
    fn land_has_lost_its_rate_over_the_time_it_stood_bare_and_the_sea_floor_nothing() {
        let land = wear(0.2, 100.0, false);
        assert!(land.erosion_rate_m_per_my > 0.0);
        assert_eq!(
            f64::from(land.eroded_thickness_m),
            f64::from(land.erosion_rate_m_per_my) * BARE_MY
        );
        let sea_floor = wear(0.2, -100.0, true);
        assert_eq!(
            (
                sea_floor.erosion_rate_m_per_my,
                sea_floor.eroded_thickness_m
            ),
            (0.0, 0.0)
        );
    }
}
