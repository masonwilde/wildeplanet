//! A planet's climate as two fields: a mean year of air temperature and of rain, each in twelve
//! equal parts, and the Köppen-Geiger class worked out of them ([`koppen`]).
//!
//! Nothing here is in a calendar. Rain is a rate, and the parts are placed by how far after the
//! northern winter solstice the first begins, which each field says, so a reader whose day or
//! year is another length multiplies by its own seconds. Climate is smooth where ground is not,
//! so these fields lie on a grid of their own and a reader finds a cell's climate by its
//! direction.

pub mod koppen;

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, LayerNames, StoredType};

/// How many equal parts of the year a climate field holds, a layer each.
pub const YEAR_PART_COUNT: usize = 12;

/// A year of one measure on a grid, a layer a part of the year.
fn year_description(
    name: &str,
    grid: CubeGrid,
    stored_type: StoredType,
    first_start_year_fraction: f64,
) -> FieldDescription {
    FieldDescription {
        layer_count: YEAR_PART_COUNT as u32,
        layer_names: LayerNames::Year {
            first_start_year_fraction,
        },
        ..FieldDescription::plain(name, grid, stored_type)
    }
}

/// Mean air temperature of each part of the year.
pub mod temperature {
    use super::*;

    pub const NAME: &str = "temperature";
    pub const UNIT: &str = "°C";
    pub const CELSIUS_PER_STEP: f64 = 0.1;
    /// The stored number of a sample whose temperature is not known.
    pub const NO_DATA: i16 = i16::MIN;

    /// What a file says of the field on a grid, its first part beginning this fraction of a
    /// year after the northern winter solstice.
    pub fn description(grid: CubeGrid, first_start_year_fraction: f64) -> FieldDescription {
        FieldDescription {
            scale: CELSIUS_PER_STEP,
            no_data: Some(f64::from(NO_DATA)),
            unit: UNIT.to_owned(),
            ..year_description(NAME, grid, StoredType::I16, first_start_year_fraction)
        }
    }

    /// What a sample stores for this many degrees Celsius, or for a temperature not known. A
    /// temperature past what the type holds is stored as the nearest it does.
    pub fn stored(celsius: Option<f64>) -> i16 {
        let (least, most) = (f64::from(NO_DATA + 1), f64::from(i16::MAX));
        celsius.map_or(NO_DATA, |celsius| {
            (celsius / CELSIUS_PER_STEP).round().clamp(least, most) as i16
        })
    }
}

/// Mean rain of each part of the year, snow as the water it melts to, as a rate.
pub mod rain {
    use super::*;

    pub const NAME: &str = "rain";
    pub const UNIT: &str = "mm/day";
    pub const MM_PER_DAY_PER_STEP: f64 = 0.01;
    /// The stored number of a sample whose rain is not known.
    pub const NO_DATA: u16 = u16::MAX;

    /// The seconds of the day the rate is by, whatever a reader's own day is.
    pub const SECONDS_PER_DAY: f64 = 86_400.0;

    /// What a file says of the field on a grid, its first part beginning this fraction of a
    /// year after the northern winter solstice.
    pub fn description(grid: CubeGrid, first_start_year_fraction: f64) -> FieldDescription {
        FieldDescription {
            scale: MM_PER_DAY_PER_STEP,
            no_data: Some(f64::from(NO_DATA)),
            unit: UNIT.to_owned(),
            ..year_description(NAME, grid, StoredType::U16, first_start_year_fraction)
        }
    }

    /// What a sample stores for this many millimetres a day, or for a rain not known. A rate
    /// past what the type holds is stored as the nearest it does.
    pub fn stored(mm_per_day: Option<f64>) -> u16 {
        let most = f64::from(NO_DATA - 1);
        mm_per_day.map_or(NO_DATA, |mm_per_day| {
            (mm_per_day / MM_PER_DAY_PER_STEP).round().clamp(0.0, most) as u16
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::field::{Field, Values};
    use crate::planet::tests::header;
    use crate::planet::{PlanetReader, PlanetWriter};

    const FIRST_START_YEAR_FRACTION: f64 = 0.0277;

    fn written_and_read(fields: &[&Field]) -> PlanetReader<Cursor<Vec<u8>>> {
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
        let celsius_of = |index: usize| index as f64 * 0.137 - 60.0;
        let mm_per_day_of = |index: usize| index as f64 * 0.0437;
        let value_count = YEAR_PART_COUNT * sample_count;
        let warmth = Field::new(
            temperature::description(grid, FIRST_START_YEAR_FRACTION),
            Values::I16(
                (0..value_count)
                    .map(|index| temperature::stored(Some(celsius_of(index))))
                    .collect(),
            ),
        )
        .unwrap();
        let wet = Field::new(
            rain::description(grid, FIRST_START_YEAR_FRACTION),
            Values::U16(
                (0..value_count)
                    .map(|index| rain::stored(Some(mm_per_day_of(index))))
                    .collect(),
            ),
        )
        .unwrap();
        let mut planet = written_and_read(&[&warmth, &wet]);
        let warmth = planet.read_field(temperature::NAME).unwrap().unwrap();
        let wet = planet.read_field(rain::NAME).unwrap().unwrap();
        assert_eq!(
            warmth.description().layer_names,
            LayerNames::Year {
                first_start_year_fraction: FIRST_START_YEAR_FRACTION
            }
        );
        for part in 0..YEAR_PART_COUNT {
            for sample in 0..sample_count {
                let index = part * sample_count + sample;
                let celsius = warmth.value(part, sample).unwrap();
                let mm_per_day = wet.value(part, sample).unwrap();
                assert!(
                    (celsius - celsius_of(index)).abs()
                        <= temperature::CELSIUS_PER_STEP / 2.0 + 1e-9,
                    "{celsius} for {}",
                    celsius_of(index)
                );
                assert!(
                    (mm_per_day - mm_per_day_of(index)).abs()
                        <= rain::MM_PER_DAY_PER_STEP / 2.0 + 1e-9,
                    "{mm_per_day} for {}",
                    mm_per_day_of(index)
                );
            }
        }
    }

    #[test]
    fn not_known_is_kept_apart_from_every_value() {
        let grid = CubeGrid::new(1);
        let warmth = temperature::description(grid, 0.0);
        let wet = rain::description(grid, 0.0);
        assert_eq!(warmth.value_of(f64::from(temperature::stored(None))), None);
        assert_eq!(wet.value_of(f64::from(rain::stored(None))), None);
        for celsius in [-89.2, 0.0, 56.7, -5000.0, 5000.0] {
            let stored = f64::from(temperature::stored(Some(celsius)));
            assert!(
                warmth.value_of(stored).is_some(),
                "{celsius} reads as not known"
            );
        }
        for mm_per_day in [0.0, 0.004, 300.0, 5000.0, -1.0] {
            let stored = f64::from(rain::stored(Some(mm_per_day)));
            assert!(
                wet.value_of(stored).is_some(),
                "{mm_per_day} reads as not known"
            );
        }
    }
}
