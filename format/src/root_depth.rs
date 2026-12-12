//! How deep the roots of what grows on a cell reach, as a field.
//!
//! Roots bind soil, so ground under plants holds a steeper slope than bare ground of the same
//! soil. The depth is the one above which 95 % of the roots lie and not the deepest root's,
//! since a slope is held by where the roots are thick. It is counted down from the solid
//! ground, as a column's strata are, so a reader sets it against the strata's tops. How
//! strongly the roots hold is the reader's to say from the cell's biome (`biome`).

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, StoredType};

pub const NAME: &str = "root depth";
pub const UNIT: &str = "m";
pub const METRES_PER_STEP: f64 = 0.01;

/// The stored number of a sample whose root depth is not known, as over the sea.
pub const NOT_KNOWN: u16 = u16::MAX;

/// What a file says of the field on a grid: one layer of depths in metres.
pub fn description(grid: CubeGrid) -> FieldDescription {
    FieldDescription {
        scale: METRES_PER_STEP,
        no_data: Some(f64::from(NOT_KNOWN)),
        unit: UNIT.to_owned(),
        ..FieldDescription::plain(NAME, grid, StoredType::U16)
    }
}

/// What a sample stores for roots reaching this many metres down, or for a depth not known. A
/// depth past what the type holds is stored as the deepest it does, and one above the ground as
/// nought.
pub fn stored(depth_m: Option<f64>) -> u16 {
    let deepest = f64::from(NOT_KNOWN - 1);
    depth_m.map_or(NOT_KNOWN, |depth_m| {
        (depth_m / METRES_PER_STEP).round().clamp(0.0, deepest) as u16
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_depth_reads_back_to_within_half_a_step() {
        let description = description(CubeGrid::new(1));
        for depth_m in [0.0, 0.004, 0.3, 1.237, 68.0] {
            let read_m = description
                .value_of(f64::from(stored(Some(depth_m))))
                .unwrap();
            assert!(
                (read_m - depth_m).abs() <= METRES_PER_STEP / 2.0 + 1e-9,
                "{read_m} for {depth_m}"
            );
        }
    }

    #[test]
    fn not_known_is_kept_apart_from_every_depth() {
        let description = description(CubeGrid::new(1));
        assert_eq!(description.value_of(f64::from(stored(None))), None);
        for depth_m in [0.0, 68.0, 5_000.0, -1.0] {
            assert!(
                description
                    .value_of(f64::from(stored(Some(depth_m))))
                    .is_some(),
                "{depth_m} reads as not known"
            );
        }
    }
}
