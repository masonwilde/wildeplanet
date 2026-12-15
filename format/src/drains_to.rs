//! Where the water that falls on each cell first meets the planet's water, as a field: a
//! reach, a body of standing water, the sea, or a sink on dry land.
//!
//! It is the routing its writer did, stored so that no reader routes water over the cells'
//! mean heights for itself and comes to another answer than the watercourses the file holds.
//! A reach's watershed is the cells that drain to it and to every reach and body above it.
//!
//! A cell names a reach or a body by its place in the file's water (`water`), stored as a
//! reach stores what it flows into: a reach's own number, and a body's after the reaches'. So
//! reading a number takes how many reaches the file's water has.

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, StoredType};
use crate::water::Downstream;

pub const NAME: &str = "drains_to";

/// The stored number of a cell whose water runs straight to the sea, and of a cell of the sea.
pub const TO_SEA: u32 = u32::MAX;

/// The stored number of a cell whose water ends on dry land, soaking in or drying up, without
/// meeting a reach or a body.
pub const TO_SINK: u32 = u32::MAX - 1;

/// The stored number of a cell whose drainage is not known.
pub const NO_DATA: u32 = u32::MAX - 2;

/// Where a cell's water goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainsTo {
    /// The reach standing here in the water's reaches.
    Reach(u32),
    /// The body standing here in the water's bodies.
    Body(u32),
    Sea,
    Sink,
}

/// What a file says of the field on a grid: one layer of numbers.
pub fn description(grid: CubeGrid) -> FieldDescription {
    FieldDescription {
        no_data: Some(f64::from(NO_DATA)),
        ..FieldDescription::plain(NAME, grid, StoredType::U32)
    }
}

/// What a sample stores for where its water goes in a planet of this many reaches,
/// [`NO_DATA`] for not known.
pub fn stored_number(drains_to: Option<DrainsTo>, reach_count: u32) -> u32 {
    match drains_to {
        None => NO_DATA,
        Some(DrainsTo::Sea) => TO_SEA,
        Some(DrainsTo::Sink) => TO_SINK,
        Some(DrainsTo::Reach(reach)) => Downstream::Reach(reach).encode(reach_count),
        Some(DrainsTo::Body(body)) => Downstream::Body(body).encode(reach_count),
    }
}

/// Where the water of a sample storing this number goes in a planet of this many reaches,
/// none for not known.
pub fn drains_to(stored_number: u32, reach_count: u32) -> Option<DrainsTo> {
    match stored_number {
        NO_DATA => None,
        TO_SEA => Some(DrainsTo::Sea),
        TO_SINK => Some(DrainsTo::Sink),
        number => Some(match Downstream::decode(number, reach_count) {
            Downstream::Body(body) => DrainsTo::Body(body),
            Downstream::Reach(reach) => DrainsTo::Reach(reach),
            Downstream::Nothing => DrainsTo::Sea,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REACH_COUNT: u32 = 7;

    #[test]
    fn every_ending_reads_back_as_stored_and_each_is_stored_apart() {
        let endings = [
            None,
            Some(DrainsTo::Sea),
            Some(DrainsTo::Sink),
            Some(DrainsTo::Reach(0)),
            Some(DrainsTo::Reach(REACH_COUNT - 1)),
            Some(DrainsTo::Body(0)),
            Some(DrainsTo::Body(3)),
        ];
        let stored = endings.map(|ending| stored_number(ending, REACH_COUNT));
        for (ending, number) in endings.into_iter().zip(stored) {
            assert_eq!(drains_to(number, REACH_COUNT), ending);
            assert_eq!(stored.iter().filter(|&&other| other == number).count(), 1);
        }
    }

    #[test]
    fn a_cell_not_known_is_no_data_to_a_reader_of_the_field() {
        let description = description(CubeGrid::new(1));
        assert_eq!(description.value_of(f64::from(NO_DATA)), None);
        let to_sea = stored_number(Some(DrainsTo::Sea), REACH_COUNT);
        assert!(description.value_of(f64::from(to_sea)).is_some());
    }
}
