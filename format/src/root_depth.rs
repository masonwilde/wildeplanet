//! How deep the roots of what grows on a cell reach, as a field: the depth above which 95 % of
//! the roots lie (D95, as Schenk and Jackson 2002 use it), counted down from the solid ground
//! as a column's strata are. It stands in for how far down roots bind the soil. How strongly
//! they hold is the reader's to say from the cell's biome (`biome`).

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, StoredType};

pub const NAME: &str = "root_depth";
pub const UNIT: &str = "m";
pub const SCALE_M: f64 = 0.01;
pub const NO_DATA: u16 = u16::MAX;

/// What a file says of the field on a grid: one layer of depths in metres.
pub fn description(grid: CubeGrid) -> FieldDescription {
    FieldDescription::measure(
        NAME,
        grid,
        StoredType::U16,
        UNIT,
        SCALE_M,
        f64::from(NO_DATA),
    )
}

/// What a sample stores for roots reaching this many metres down: [`NO_DATA`] for none and for
/// what is not a number, the deepest the type holds for a depth past it, and nought for one
/// above the ground.
pub fn stored_number(depth_m: Option<f64>) -> u16 {
    StoredType::U16.stored_number_of(depth_m, SCALE_M, 0.0, Some(f64::from(NO_DATA))) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::field::tests::assert_within_half_scale;

    #[test]
    fn a_depth_reads_back_to_within_half_a_step() {
        let description = description(CubeGrid::new(1));
        for depth_m in [0.0, 0.004, 0.3, 1.237, 68.0] {
            let read_m = description
                .value_of(f64::from(stored_number(Some(depth_m))))
                .unwrap();
            assert_within_half_scale(read_m, depth_m, SCALE_M);
        }
    }

    #[test]
    fn no_depth_and_what_is_not_a_number_are_stored_as_no_data_and_every_depth_apart_from_it() {
        let description = description(CubeGrid::new(1));
        for not_known in [None, Some(f64::NAN)] {
            assert_eq!(stored_number(not_known), NO_DATA);
        }
        for depth_m in [0.0, 68.0, 5_000.0, -1.0] {
            assert!(
                description
                    .value_of(f64::from(stored_number(Some(depth_m))))
                    .is_some(),
                "{depth_m} reads as no data"
            );
        }
    }
}
