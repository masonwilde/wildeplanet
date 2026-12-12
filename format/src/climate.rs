//! A planet's climate as two fields: a mean year of air temperature and of rain, each in twelve
//! equal parts, and the Köppen-Geiger class worked out of them ([`koppen`]).
//!
//! Nothing here is in a calendar. Rain is a rate, and the parts are placed by how far after the
//! northern winter solstice the first begins, which each field says, so a reader whose day or
//! year is another length multiplies by its own seconds. A writer whose source is in calendar
//! months spreads them onto the equal parts. Climate is smooth where ground is not, so these
//! fields lie on a grid of their own and a reader finds a cell's climate by its direction.

pub mod koppen;

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, LayerNames, StoredType};

/// How many equal parts of the year a climate field holds, a layer each.
pub const YEAR_PART_COUNT: usize = 12;

/// A measure's description with a layer for each part of the year.
fn with_year_layers(
    description: FieldDescription,
    first_start_year_fraction: f64,
) -> FieldDescription {
    FieldDescription {
        layer_count: YEAR_PART_COUNT as u32,
        layer_names: LayerNames::Year {
            first_start_year_fraction,
        },
        ..description
    }
}

/// Mean air temperature of each part of the year.
pub mod temperature {
    use super::*;

    pub const NAME: &str = "temperature";
    pub const UNIT: &str = "°C";
    pub const SCALE_C: f64 = 0.1;
    pub const NO_DATA: i16 = i16::MIN;

    /// What a file says of the field on a grid, its first part beginning this fraction of a
    /// year after the northern winter solstice.
    pub fn description(grid: CubeGrid, first_start_year_fraction: f64) -> FieldDescription {
        with_year_layers(
            FieldDescription::measure(
                NAME,
                grid,
                StoredType::I16,
                UNIT,
                SCALE_C,
                f64::from(NO_DATA),
            ),
            first_start_year_fraction,
        )
    }

    /// What a sample stores for this many degrees Celsius: [`NO_DATA`] for none and for what is
    /// not a number, and the nearest the type holds for a temperature past it.
    pub fn stored_number(celsius: Option<f64>) -> i16 {
        StoredType::I16.stored_number_of(celsius, SCALE_C, 0.0, Some(f64::from(NO_DATA))) as i16
    }
}

/// Mean rain of each part of the year, snow as the water it melts to, as a rate.
pub mod rain {
    use super::*;

    pub const NAME: &str = "rain";
    pub const UNIT: &str = "mm/day";
    pub const SCALE_MM_PER_DAY: f64 = 0.01;
    pub const NO_DATA: u16 = u16::MAX;

    /// The day the rate is by, whatever a reader's own day is.
    pub const DAY_S: f64 = 86_400.0;

    /// What a file says of the field on a grid, its first part beginning this fraction of a
    /// year after the northern winter solstice.
    pub fn description(grid: CubeGrid, first_start_year_fraction: f64) -> FieldDescription {
        with_year_layers(
            FieldDescription::measure(
                NAME,
                grid,
                StoredType::U16,
                UNIT,
                SCALE_MM_PER_DAY,
                f64::from(NO_DATA),
            ),
            first_start_year_fraction,
        )
    }

    /// What a sample stores for this many millimetres a day: [`NO_DATA`] for none and for what
    /// is not a number, and the nearest the type holds for a rate past it.
    pub fn stored_number(mm_per_day: Option<f64>) -> u16 {
        StoredType::U16.stored_number_of(
            mm_per_day,
            SCALE_MM_PER_DAY,
            0.0,
            Some(f64::from(NO_DATA)),
        ) as u16
    }
}

/// How far after the December solstice Earth's January begins, as a fraction of a year: about
/// ten days of 365.25 (worked out).
#[cfg(test)]
pub(crate) const JANUARY_START_YEAR_FRACTION: f64 = 0.0277;

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::field::tests::assert_within_half_scale;
    use crate::field::{Field, Values};
    use crate::planet::tests::header;
    use crate::planet::{PlanetReader, PlanetWriter};

    fn reopened_planet(fields: &[&Field]) -> PlanetReader<Cursor<Vec<u8>>> {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        for field in fields {
            writer.write_field(field).unwrap();
        }
        PlanetReader::open(writer.finish().unwrap()).unwrap()
    }

    #[test]
    fn a_year_of_temperature_and_rain_reads_back_from_a_file_to_within_half_a_step() {
        let grid = CubeGrid::new(4);
        let sample_count = grid.sample_count();
        // Values spread over what each field holds, no two alike and none on a stored step.
        let celsius_of = |index: usize| index as f64 * 0.137 - 60.0;
        let mm_per_day_of = |index: usize| index as f64 * 0.0437;
        let value_count = YEAR_PART_COUNT * sample_count;
        let temperature_field = Field::new(
            temperature::description(grid, JANUARY_START_YEAR_FRACTION),
            Values::I16(
                (0..value_count)
                    .map(|index| temperature::stored_number(Some(celsius_of(index))))
                    .collect(),
            ),
        )
        .unwrap();
        let rain_field = Field::new(
            rain::description(grid, JANUARY_START_YEAR_FRACTION),
            Values::U16(
                (0..value_count)
                    .map(|index| rain::stored_number(Some(mm_per_day_of(index))))
                    .collect(),
            ),
        )
        .unwrap();
        let mut planet = reopened_planet(&[&temperature_field, &rain_field]);
        let temperature_field = planet.read_field(temperature::NAME).unwrap().unwrap();
        let rain_field = planet.read_field(rain::NAME).unwrap().unwrap();
        assert_eq!(
            temperature_field.description().layer_names,
            LayerNames::Year {
                first_start_year_fraction: JANUARY_START_YEAR_FRACTION
            }
        );
        for part in 0..YEAR_PART_COUNT {
            for sample in 0..sample_count {
                let index = part * sample_count + sample;
                assert_within_half_scale(
                    temperature_field.value(part, sample).unwrap(),
                    celsius_of(index),
                    temperature::SCALE_C,
                );
                assert_within_half_scale(
                    rain_field.value(part, sample).unwrap(),
                    mm_per_day_of(index),
                    rain::SCALE_MM_PER_DAY,
                );
            }
        }
    }

    #[test]
    fn no_value_and_what_is_not_a_number_are_stored_as_no_data_and_every_value_apart_from_it() {
        let grid = CubeGrid::new(1);
        let temperature_description = temperature::description(grid, 0.0);
        let rain_description = rain::description(grid, 0.0);
        for not_known in [None, Some(f64::NAN)] {
            assert_eq!(temperature::stored_number(not_known), temperature::NO_DATA);
            assert_eq!(rain::stored_number(not_known), rain::NO_DATA);
        }
        for celsius in [-89.2, 0.0, 56.7, -5000.0, 5000.0] {
            let stored_number = f64::from(temperature::stored_number(Some(celsius)));
            assert!(
                temperature_description.value_of(stored_number).is_some(),
                "{celsius} reads as no data"
            );
        }
        for mm_per_day in [0.0, 0.004, 300.0, 5000.0, -1.0] {
            let stored_number = f64::from(rain::stored_number(Some(mm_per_day)));
            assert!(
                rain_description.value_of(stored_number).is_some(),
                "{mm_per_day} reads as no data"
            );
        }
    }
}
