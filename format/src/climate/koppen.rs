//! The Köppen-Geiger climate class of a place from its mean year, by the criteria of Beck et al.
//! 2018 (Scientific Data 5, 180214, table 2, after Peel et al. 2007).
//!
//! The criteria are written for Earth's months in millimetres. Here a part of the year stands
//! for a month and its rain is a rate, turned into the depth a twelfth of Earth's year would
//! take from it, so the thresholds are Earth's whatever calendar the planet keeps. Summer is the
//! warmer of the two half years centred on the solstices, found from the place's own
//! temperatures, so nothing asks which hemisphere it lies in.

use std::io;
use std::ops::Range;

use super::{YEAR_PART_COUNT, rain, temperature};
use crate::bytes::malformed;
use crate::field::{Field, FieldDescription, LayerNames};
use crate::material::named_list;

named_list! {
    /// A Köppen-Geiger class, in the order Beck's legend numbers them.
    Class {
        Af = "Af",
        Am = "Am",
        Aw = "Aw",
        BWh = "BWh",
        BWk = "BWk",
        BSh = "BSh",
        BSk = "BSk",
        Csa = "Csa",
        Csb = "Csb",
        Csc = "Csc",
        Cwa = "Cwa",
        Cwb = "Cwb",
        Cwc = "Cwc",
        Cfa = "Cfa",
        Cfb = "Cfb",
        Cfc = "Cfc",
        Dsa = "Dsa",
        Dsb = "Dsb",
        Dsc = "Dsc",
        Dsd = "Dsd",
        Dwa = "Dwa",
        Dwb = "Dwb",
        Dwc = "Dwc",
        Dwd = "Dwd",
        Dfa = "Dfa",
        Dfb = "Dfb",
        Dfc = "Dfc",
        Dfd = "Dfd",
        ET = "ET",
        EF = "EF",
    }
}

/// The five groups the classes fall in, by their first letter.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    Tropical,
    Arid,
    Temperate,
    Cold,
    Polar,
}

impl Class {
    pub fn group(self) -> Group {
        match self.name().as_bytes()[0] {
            b'A' => Group::Tropical,
            b'B' => Group::Arid,
            b'C' => Group::Temperate,
            b'D' => Group::Cold,
            _ => Group::Polar,
        }
    }
}

/// A place's mean year: each part's mean air temperature and mean rain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Year {
    pub celsius: [f64; YEAR_PART_COUNT],
    pub rain_mm_per_day: [f64; YEAR_PART_COUNT],
    /// How far after the northern winter solstice the first part begins, as a fraction of the
    /// year.
    pub first_start_year_fraction: f64,
}

/// The Julian year, in days of [`rain::DAY_S`].
const EARTH_DAYS_PER_YEAR: f64 = 365.25;

/// The days in a twelfth of Earth's year, which the criteria's months are taken as.
const EARTH_DAYS_PER_YEAR_PART: f64 = EARTH_DAYS_PER_YEAR / YEAR_PART_COUNT as f64;

/// The half of the year centred on the northern summer solstice, in fractions of a year after
/// the northern winter solstice.
const NORTHERN_SUMMER: Range<f64> = 0.25..0.75;

/// The criteria's own numbers (Beck's table 2): temperatures of the coldest month, the warmest
/// month and the year's mean, and rain of the driest month or of the year.
const TROPICAL_MIN_COLDEST_C: f64 = 18.0;
const HOT_ARID_MIN_MEAN_C: f64 = 18.0;
const TEMPERATE_MIN_COLDEST_C: f64 = 0.0;
const POLAR_MAX_WARMEST_C: f64 = 10.0;
const TUNDRA_MIN_WARMEST_C: f64 = 0.0;
const HOT_SUMMER_MIN_WARMEST_C: f64 = 22.0;
const WARM_MONTH_MIN_C: f64 = 10.0;
const WARM_SUMMER_MIN_WARM_MONTHS: usize = 4;
const VERY_COLD_MAX_COLDEST_C: f64 = -38.0;
const RAINFOREST_MIN_DRIEST_MM_PER_MONTH: f64 = 60.0;
const MONSOON_DRIEST_MM_PER_MONTH: f64 = 100.0;
const MONSOON_YEAR_DIVISOR: f64 = 25.0;
const DRY_SUMMER_MAX_DRIEST_MM_PER_MONTH: f64 = 40.0;
const DRY_SUMMER_WINTER_DIVISOR: f64 = 3.0;
const DRY_WINTER_SUMMER_DIVISOR: f64 = 10.0;
const ONE_SEASON_FRACTION: f64 = 0.7;
const ARID_MM_PER_YEAR_PER_MEAN_C: f64 = 20.0;
const ARID_SUMMER_RAIN_ALLOWANCE_MM_PER_YEAR: f64 = 280.0;
const ARID_EVEN_RAIN_ALLOWANCE_MM_PER_YEAR: f64 = 140.0;
const DESERT_ARID_FRACTION: f64 = 0.5;

/// When the rain of a temperate or cold year falls: the classes' second letter, s, w or f.
#[derive(Clone, Copy)]
enum RainPattern {
    DrySummer,
    DryWinter,
    NoDrySeason,
}

/// How warm the summer of a temperate or cold year is: the classes' third letter, a, b, c or d.
#[derive(Clone, Copy)]
enum SummerHeat {
    Hot,
    Warm,
    Cool,
    /// Cool, after a very cold winter. Only a cold year has it.
    VeryCold,
}

impl Class {
    /// The temperate class of a rain pattern and a summer heat.
    fn temperate(rain_pattern: RainPattern, summer_heat: SummerHeat) -> Class {
        use RainPattern::{DrySummer, DryWinter, NoDrySeason};
        use SummerHeat::{Cool, Hot, VeryCold, Warm};
        match (rain_pattern, summer_heat) {
            (DrySummer, Hot) => Class::Csa,
            (DrySummer, Warm) => Class::Csb,
            (DrySummer, Cool | VeryCold) => Class::Csc,
            (DryWinter, Hot) => Class::Cwa,
            (DryWinter, Warm) => Class::Cwb,
            (DryWinter, Cool | VeryCold) => Class::Cwc,
            (NoDrySeason, Hot) => Class::Cfa,
            (NoDrySeason, Warm) => Class::Cfb,
            (NoDrySeason, Cool | VeryCold) => Class::Cfc,
        }
    }

    /// The cold class of a rain pattern and a summer heat.
    fn cold(rain_pattern: RainPattern, summer_heat: SummerHeat) -> Class {
        use RainPattern::{DrySummer, DryWinter, NoDrySeason};
        use SummerHeat::{Cool, Hot, VeryCold, Warm};
        match (rain_pattern, summer_heat) {
            (DrySummer, Hot) => Class::Dsa,
            (DrySummer, Warm) => Class::Dsb,
            (DrySummer, Cool) => Class::Dsc,
            (DrySummer, VeryCold) => Class::Dsd,
            (DryWinter, Hot) => Class::Dwa,
            (DryWinter, Warm) => Class::Dwb,
            (DryWinter, Cool) => Class::Dwc,
            (DryWinter, VeryCold) => Class::Dwd,
            (NoDrySeason, Hot) => Class::Dfa,
            (NoDrySeason, Warm) => Class::Dfb,
            (NoDrySeason, Cool) => Class::Dfc,
            (NoDrySeason, VeryCold) => Class::Dfd,
        }
    }
}

impl Year {
    /// Whether each part lies in the half year centred on the northern winter solstice, by
    /// where its middle falls.
    fn parts_in_northern_winter(&self) -> [bool; YEAR_PART_COUNT] {
        std::array::from_fn(|part| {
            let middle = (self.first_start_year_fraction
                + (part as f64 + 0.5) / YEAR_PART_COUNT as f64)
                .rem_euclid(1.0);
            !NORTHERN_SUMMER.contains(&middle)
        })
    }

    /// The year's class. Two rules are Peel et al. 2007's own words (section 2), which Beck's
    /// table follows: "the B climates must be identified first", so a dry place too cold for
    /// trees is arid and not polar, and a year that meets both the dry summer and the dry
    /// winter rule has a dry winter "if the summer precipitation was greater than the winter
    /// precipitation" and a dry summer otherwise.
    pub fn class(&self) -> Class {
        let rain_mm = self
            .rain_mm_per_day
            .map(|rate| rate * EARTH_DAYS_PER_YEAR_PART);
        let mean_c = self.celsius.iter().sum::<f64>() / YEAR_PART_COUNT as f64;
        let coldest_c = self.celsius.iter().copied().fold(f64::INFINITY, f64::min);
        let warmest_c = self
            .celsius
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        let warm_months = self
            .celsius
            .iter()
            .filter(|&&celsius| celsius > WARM_MONTH_MIN_C)
            .count();
        let year_mm: f64 = rain_mm.iter().sum();
        let driest_mm = rain_mm.iter().copied().fold(f64::INFINITY, f64::min);

        let parts_in_northern_winter = self.parts_in_northern_winter();
        let half = |in_northern_winter: bool| {
            (0..YEAR_PART_COUNT)
                .filter(move |&part| parts_in_northern_winter[part] == in_northern_winter)
        };
        let half_year_celsius_sum = |in_northern_winter: bool| {
            half(in_northern_winter)
                .map(|part| self.celsius[part])
                .sum::<f64>()
        };
        let is_summer_in_northern_winter =
            half_year_celsius_sum(true) > half_year_celsius_sum(false);
        let summer = HalfYear::from_rain(&rain_mm, half(is_summer_in_northern_winter));
        let winter = HalfYear::from_rain(&rain_mm, half(!is_summer_in_northern_winter));

        let season_allowance_mm = if winter.total_mm > ONE_SEASON_FRACTION * year_mm {
            0.0
        } else if summer.total_mm > ONE_SEASON_FRACTION * year_mm {
            ARID_SUMMER_RAIN_ALLOWANCE_MM_PER_YEAR
        } else {
            ARID_EVEN_RAIN_ALLOWANCE_MM_PER_YEAR
        };
        let arid_threshold_mm = ARID_MM_PER_YEAR_PER_MEAN_C * mean_c + season_allowance_mm;
        if year_mm < arid_threshold_mm {
            let is_desert = year_mm < DESERT_ARID_FRACTION * arid_threshold_mm;
            let is_hot = mean_c >= HOT_ARID_MIN_MEAN_C;
            return match (is_desert, is_hot) {
                (true, true) => Class::BWh,
                (true, false) => Class::BWk,
                (false, true) => Class::BSh,
                (false, false) => Class::BSk,
            };
        }
        if coldest_c >= TROPICAL_MIN_COLDEST_C {
            let monsoon_min_driest_mm =
                MONSOON_DRIEST_MM_PER_MONTH - year_mm / MONSOON_YEAR_DIVISOR;
            return if driest_mm >= RAINFOREST_MIN_DRIEST_MM_PER_MONTH {
                Class::Af
            } else if driest_mm >= monsoon_min_driest_mm {
                Class::Am
            } else {
                Class::Aw
            };
        }
        if warmest_c <= POLAR_MAX_WARMEST_C {
            return if warmest_c > TUNDRA_MIN_WARMEST_C {
                Class::ET
            } else {
                Class::EF
            };
        }

        let meets_dry_summer_rule = summer.driest_mm < DRY_SUMMER_MAX_DRIEST_MM_PER_MONTH
            && summer.driest_mm < winter.wettest_mm / DRY_SUMMER_WINTER_DIVISOR;
        let meets_dry_winter_rule =
            winter.driest_mm < summer.wettest_mm / DRY_WINTER_SUMMER_DIVISOR;
        let is_summer_wetter_half = summer.total_mm > winter.total_mm;
        let rain_pattern = match (meets_dry_summer_rule, meets_dry_winter_rule) {
            (true, false) => RainPattern::DrySummer,
            (true, true) if !is_summer_wetter_half => RainPattern::DrySummer,
            (_, true) => RainPattern::DryWinter,
            (false, false) => RainPattern::NoDrySeason,
        };
        let is_temperate = coldest_c > TEMPERATE_MIN_COLDEST_C;
        let summer_heat = if warmest_c >= HOT_SUMMER_MIN_WARMEST_C {
            SummerHeat::Hot
        } else if warm_months >= WARM_SUMMER_MIN_WARM_MONTHS {
            SummerHeat::Warm
        } else if !is_temperate && coldest_c < VERY_COLD_MAX_COLDEST_C {
            SummerHeat::VeryCold
        } else {
            SummerHeat::Cool
        };
        if is_temperate {
            Class::temperate(rain_pattern, summer_heat)
        } else {
            Class::cold(rain_pattern, summer_heat)
        }
    }
}

/// What the criteria ask of one half of the year's rain.
struct HalfYear {
    total_mm: f64,
    driest_mm: f64,
    wettest_mm: f64,
}

impl HalfYear {
    fn from_rain(rain_mm: &[f64; YEAR_PART_COUNT], parts: impl Iterator<Item = usize>) -> HalfYear {
        let mut half = HalfYear {
            total_mm: 0.0,
            driest_mm: f64::INFINITY,
            wettest_mm: f64::NEG_INFINITY,
        };
        for part in parts {
            half.total_mm += rain_mm[part];
            half.driest_mm = half.driest_mm.min(rain_mm[part]);
            half.wettest_mm = half.wettest_mm.max(rain_mm[part]);
        }
        half
    }
}

/// The fraction of a year at which a climate field's year begins, refusing a field that is not
/// the year of the measure it is taken for.
fn checked_year_start(description: &FieldDescription, name: &str, unit: &str) -> io::Result<f64> {
    match description.layer_names {
        LayerNames::Year {
            first_start_year_fraction,
        } if description.name == name
            && description.unit == unit
            && description.layer_count as usize == YEAR_PART_COUNT =>
        {
            Ok(first_start_year_fraction)
        }
        _ => Err(malformed(
            "a field given for classing is not a year of temperature or of rain",
        )),
    }
}

/// The class of every sample of a planet's [`temperature`] and [`rain`], in grid order, none
/// where either is not known in any part of the year. Refuses fields that are not those two,
/// and two that do not lie on one grid from one start of the year.
pub fn classes(temperature_year: &Field, rain_year: &Field) -> io::Result<Vec<Option<Class>>> {
    let temperature_year_start = checked_year_start(
        temperature_year.description(),
        temperature::NAME,
        temperature::UNIT,
    )?;
    let rain_year_start = checked_year_start(rain_year.description(), rain::NAME, rain::UNIT)?;
    let grid = temperature_year.description().grid();
    if grid != rain_year.description().grid() || temperature_year_start != rain_year_start {
        return Err(malformed(
            "the temperature and the rain are not on one grid from one start of the year",
        ));
    }
    let class_at = |sample: usize| {
        let mut year = Year {
            celsius: [0.0; YEAR_PART_COUNT],
            rain_mm_per_day: [0.0; YEAR_PART_COUNT],
            first_start_year_fraction: temperature_year_start,
        };
        for part in 0..YEAR_PART_COUNT {
            year.celsius[part] = temperature_year.value(part, sample)?;
            year.rain_mm_per_day[part] = rain_year.value(part, sample)?;
        }
        Some(year.class())
    };
    Ok((0..grid.sample_count()).map(class_at).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::JANUARY_START_YEAR_FRACTION;
    use crate::cube::CubeGrid;
    use crate::field::Values;

    /// A year from a station's monthly normals, January first: degrees Celsius and millimetres
    /// a month, each month's depth spread over a twelfth of the year.
    fn year_from_normals(celsius: [f64; 12], mm_per_month: [f64; 12]) -> Year {
        Year {
            celsius,
            rain_mm_per_day: mm_per_month.map(|mm| mm / EARTH_DAYS_PER_YEAR_PART),
            first_start_year_fraction: JANUARY_START_YEAR_FRACTION,
        }
    }

    fn rome() -> Year {
        year_from_normals(
            [
                7.5, 8.2, 10.2, 12.6, 17.2, 21.1, 24.1, 24.5, 20.8, 16.4, 11.4, 8.4,
            ],
            [
                67.0, 73.0, 58.0, 63.0, 48.0, 34.0, 19.0, 37.0, 73.0, 113.0, 115.0, 81.0,
            ],
        )
    }

    /// The same year begun `parts` later, as the other hemisphere or another calendar has it.
    fn shifted_year(year: Year, parts: usize, first_start_year_fraction: f64) -> Year {
        let from = |values: [f64; 12]| {
            std::array::from_fn(|part| values[(part + parts) % YEAR_PART_COUNT])
        };
        Year {
            celsius: from(year.celsius),
            rain_mm_per_day: from(year.rain_mm_per_day),
            first_start_year_fraction,
        }
    }

    /// Three of these lie near a class boundary by the normals given, so other normals of the
    /// same city class it otherwise: Denver is arid by the summer share of its rain, Yakutsk
    /// has its d by a January 0.6 °C under the threshold, and Mumbai is cited as Am as well.
    #[test]
    fn named_cities_have_their_published_classes() {
        let cities = [
            (
                "Singapore",
                Class::Af,
                year_from_normals(
                    [
                        26.5, 27.1, 27.5, 28.0, 28.3, 28.3, 27.9, 27.9, 27.6, 27.6, 27.0, 26.4,
                    ],
                    [
                        235.0, 113.0, 170.0, 166.0, 171.0, 132.0, 158.0, 176.0, 169.0, 194.0,
                        256.0, 288.0,
                    ],
                ),
            ),
            (
                "Mumbai",
                Class::Aw,
                year_from_normals(
                    [
                        24.4, 24.9, 27.0, 28.7, 30.2, 29.2, 27.8, 27.5, 27.8, 28.7, 27.8, 25.9,
                    ],
                    [
                        1.0, 1.0, 0.0, 1.0, 11.0, 537.0, 719.0, 483.0, 324.0, 73.0, 14.0, 2.0,
                    ],
                ),
            ),
            (
                "Cairo",
                Class::BWh,
                year_from_normals(
                    [
                        14.0, 15.1, 17.6, 21.5, 24.9, 27.0, 28.4, 28.2, 26.6, 23.3, 19.5, 15.4,
                    ],
                    [5.0, 4.0, 4.0, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 4.0, 6.0],
                ),
            ),
            (
                "Denver",
                Class::BSk,
                year_from_normals(
                    [
                        -0.1, 1.1, 4.6, 8.6, 13.9, 19.4, 22.8, 21.8, 17.1, 10.3, 3.9, -0.7,
                    ],
                    [
                        10.0, 10.0, 23.0, 43.0, 54.0, 50.0, 55.0, 43.0, 27.0, 26.0, 16.0, 10.0,
                    ],
                ),
            ),
            ("Rome", Class::Csa, rome()),
            (
                "Hong Kong",
                Class::Cwa,
                year_from_normals(
                    [
                        16.3, 16.8, 19.1, 22.6, 25.9, 27.9, 28.8, 28.6, 27.7, 25.5, 21.8, 17.9,
                    ],
                    [
                        25.0, 54.0, 82.0, 175.0, 305.0, 456.0, 377.0, 432.0, 328.0, 101.0, 38.0,
                        27.0,
                    ],
                ),
            ),
            (
                "London",
                Class::Cfb,
                year_from_normals(
                    [
                        5.2, 5.3, 7.6, 9.9, 13.3, 16.5, 18.7, 18.5, 15.7, 12.0, 8.0, 5.5,
                    ],
                    [
                        55.0, 41.0, 42.0, 44.0, 49.0, 45.0, 45.0, 50.0, 49.0, 69.0, 59.0, 55.0,
                    ],
                ),
            ),
            (
                "Moscow",
                Class::Dfb,
                year_from_normals(
                    [
                        -6.5, -6.7, -1.0, 6.7, 13.2, 17.0, 19.2, 17.0, 11.3, 5.6, -1.2, -5.2,
                    ],
                    [
                        52.0, 41.0, 35.0, 37.0, 49.0, 80.0, 85.0, 82.0, 68.0, 71.0, 55.0, 52.0,
                    ],
                ),
            ),
            (
                "Yakutsk",
                Class::Dfd,
                year_from_normals(
                    [
                        -38.6, -33.8, -20.1, -4.8, 7.5, 16.4, 19.5, 15.2, 6.1, -7.8, -27.0, -37.6,
                    ],
                    [
                        9.0, 8.0, 7.0, 8.0, 20.0, 36.0, 39.0, 38.0, 29.0, 16.0, 16.0, 11.0,
                    ],
                ),
            ),
            (
                "Nuuk",
                Class::ET,
                year_from_normals(
                    [
                        -7.4, -7.8, -8.0, -3.8, 0.6, 3.9, 6.5, 6.1, 3.5, -0.6, -3.6, -6.2,
                    ],
                    [
                        39.0, 47.0, 50.0, 46.0, 55.0, 62.0, 82.0, 89.0, 88.0, 70.0, 74.0, 54.0,
                    ],
                ),
            ),
            (
                "Vostok",
                Class::EF,
                year_from_normals(
                    [
                        -32.0, -44.3, -57.9, -64.8, -65.8, -65.3, -66.7, -67.9, -66.0, -57.1,
                        -43.3, -32.1,
                    ],
                    [1.0, 1.0, 2.0, 2.0, 3.0, 2.0, 2.0, 2.0, 2.0, 2.0, 1.0, 1.0],
                ),
            ),
        ];
        for (city, class, year) in cities {
            assert_eq!(year.class(), class, "{city}");
        }
    }

    #[test]
    fn a_year_turned_half_round_as_the_other_hemisphere_has_it_keeps_its_class() {
        assert_eq!(
            shifted_year(rome(), 6, JANUARY_START_YEAR_FRACTION).class(),
            Class::Csa
        );
    }

    #[test]
    fn a_year_begun_a_quarter_later_is_classed_by_where_it_says_it_begins() {
        let mut dry_april = [100.0; 12];
        dry_april[3] = 20.0;
        let summer_opens_dry = year_from_normals(rome().celsius, dry_april);
        assert_eq!(summer_opens_dry.class(), Class::Csa);
        assert_eq!(
            shifted_year(summer_opens_dry, 3, JANUARY_START_YEAR_FRACTION + 0.25).class(),
            Class::Csa
        );
        let mislabelled_year = shifted_year(summer_opens_dry, 3, JANUARY_START_YEAR_FRACTION);
        assert_eq!(
            mislabelled_year.class(),
            Class::Cfa,
            "April's drought was still found in summer"
        );
    }

    #[test]
    fn rain_that_meets_both_dry_seasons_is_dry_winter_only_when_summer_is_the_wetter_half() {
        let celsius = [
            2.0, 3.0, 6.0, 10.0, 14.0, 18.0, 20.0, 19.0, 15.0, 11.0, 6.0, 3.0,
        ];
        let wet_winter = year_from_normals(
            celsius,
            [
                150.0, 2.0, 120.0, 30.0, 30.0, 30.0, 30.0, 30.0, 30.0, 150.0, 150.0, 150.0,
            ],
        );
        let wet_summer = year_from_normals(
            celsius,
            [
                35.0, 3.0, 35.0, 5.0, 200.0, 200.0, 200.0, 200.0, 200.0, 35.0, 35.0, 110.0,
            ],
        );
        assert_eq!(wet_winter.class(), Class::Csb);
        assert_eq!(wet_summer.class(), Class::Cwb);

        // Rates whose two halves sum to the same depth exactly, each a whole count of
        // sixteenths so no rounding parts them.
        let halves_alike = Year {
            celsius,
            rain_mm_per_day: [
                1.0, 1.0, 0.0625, 0.125, 2.0, 2.0, 2.0, 2.0, 2.0, 1.0625, 3.0, 4.0,
            ],
            first_start_year_fraction: JANUARY_START_YEAR_FRACTION,
        };
        assert_eq!(halves_alike.class(), Class::Csb);
    }

    #[test]
    fn an_arid_year_is_arid_though_it_is_hot_enough_for_the_tropics_or_cold_enough_for_tundra() {
        let niamey = year_from_normals(
            [
                24.3, 27.3, 31.0, 33.9, 34.0, 31.5, 29.0, 27.9, 29.0, 30.8, 28.1, 25.0,
            ],
            [
                0.0, 0.0, 4.0, 6.0, 34.0, 69.0, 154.0, 171.0, 92.0, 14.0, 1.0, 0.0,
            ],
        );
        assert_eq!(niamey.class(), Class::BSh);
        let high_dry_plateau = year_from_normals(
            [
                -2.0, -1.0, 1.0, 3.0, 5.0, 6.5, 7.0, 6.5, 5.0, 3.0, 1.0, -1.0,
            ],
            [
                2.0, 2.0, 4.0, 8.0, 15.0, 25.0, 35.0, 30.0, 15.0, 8.0, 4.0, 2.0,
            ],
        );
        assert_eq!(high_dry_plateau.class(), Class::BWk);
    }

    #[test]
    fn a_coldest_month_at_freezing_parts_temperate_from_cold() {
        let with_january_at = |celsius: f64| {
            year_from_normals(
                [
                    celsius, 2.0, 6.0, 11.0, 16.0, 21.0, 23.0, 22.0, 18.0, 12.0, 6.0, 2.0,
                ],
                [80.0; 12],
            )
        };
        assert_eq!(with_january_at(0.5).class(), Class::Cfa);
        assert_eq!(with_january_at(-0.5).class(), Class::Dfa);
        assert_eq!(with_january_at(0.0).class(), Class::Dfa);
    }

    #[test]
    fn rain_that_falls_in_winter_needs_less_of_it_to_escape_the_arid_classes() {
        let rain_in = |winter_mm: f64, summer_mm: f64| {
            let mm = [
                winter_mm, winter_mm, winter_mm, summer_mm, summer_mm, summer_mm, summer_mm,
                summer_mm, summer_mm, winter_mm, winter_mm, winter_mm,
            ];
            year_from_normals(rome().celsius, mm)
        };
        assert_eq!(rain_in(60.0, 5.0).class(), Class::Csa);
        assert_eq!(rain_in(5.0, 60.0).class(), Class::BSk);
    }

    #[test]
    fn a_class_is_in_the_group_its_first_letter_names() {
        assert_eq!(Class::Aw.group(), Group::Tropical);
        assert_eq!(Class::BSk.group(), Group::Arid);
        assert_eq!(Class::Cfc.group(), Group::Temperate);
        assert_eq!(Class::Dsa.group(), Group::Cold);
        assert_eq!(Class::ET.group(), Group::Polar);
        assert_eq!(Class::EF.group(), Group::Polar);
        assert_eq!(Class::from_name("Dfd"), Some(Class::Dfd));
    }

    /// One year laid on every sample of a small grid as a file stores it.
    fn fields_of_year(year: &Year) -> (Field, Field) {
        let grid = CubeGrid::new(2);
        let sample_count = grid.sample_count();
        let part_of_each_value =
            || (0..YEAR_PART_COUNT * sample_count).map(|index| index / sample_count);
        let temperature_numbers = part_of_each_value()
            .map(|part| temperature::stored_number(Some(year.celsius[part])))
            .collect();
        let rain_numbers = part_of_each_value()
            .map(|part| rain::stored_number(Some(year.rain_mm_per_day[part])))
            .collect();
        (
            Field::new(
                temperature::description(grid, year.first_start_year_fraction),
                Values::I16(temperature_numbers),
            )
            .unwrap(),
            Field::new(
                rain::description(grid, year.first_start_year_fraction),
                Values::U16(rain_numbers),
            )
            .unwrap(),
        )
    }

    #[test]
    fn fields_are_classed_sample_by_sample_and_a_sample_missing_any_part_has_no_class() {
        let (temperature_field, rain_field) = fields_of_year(&rome());
        let sample_count = temperature_field.description().grid().sample_count();
        let Values::I16(mut temperature_numbers) = temperature_field.values().clone() else {
            panic!("temperature is not stored as i16");
        };
        temperature_numbers[7 * sample_count + 5] = temperature::NO_DATA;
        let temperature_field = Field::new(
            temperature_field.description().clone(),
            Values::I16(temperature_numbers),
        )
        .unwrap();
        let classed = classes(&temperature_field, &rain_field).unwrap();
        assert_eq!(classed[5], None);
        assert_eq!(
            classed
                .iter()
                .filter(|&&class| class == Some(Class::Csa))
                .count(),
            sample_count - 1
        );
    }

    #[test]
    fn fields_that_are_not_one_planets_temperature_and_rain_are_refused() {
        let (temperature_field, rain_field) = fields_of_year(&rome());
        assert!(classes(&temperature_field, &rain_field).is_ok());
        assert!(
            classes(&rain_field, &temperature_field).is_err(),
            "rain taken for temperature"
        );

        let year_begun_later = shifted_year(rome(), 0, JANUARY_START_YEAR_FRACTION + 0.25);
        let (_, rain_begun_later) = fields_of_year(&year_begun_later);
        assert!(classes(&temperature_field, &rain_begun_later).is_err());

        let wider = CubeGrid::new(4);
        let rain_on_wider_grid = Field::new(
            rain::description(wider, JANUARY_START_YEAR_FRACTION),
            Values::U16(vec![0; YEAR_PART_COUNT * wider.sample_count()]),
        )
        .unwrap();
        assert!(classes(&temperature_field, &rain_on_wider_grid).is_err());

        let rain_numbers = rain_field.values().clone();
        let rain_described = |description: FieldDescription, values: Values| {
            Field::new(description, values).unwrap()
        };
        let in_another_unit = rain_described(
            FieldDescription {
                unit: "in/day".to_owned(),
                ..rain_field.description().clone()
            },
            rain_numbers.clone(),
        );
        assert!(classes(&temperature_field, &in_another_unit).is_err());
        let without_a_year = rain_described(
            FieldDescription {
                layer_names: LayerNames::Plain,
                ..rain_field.description().clone()
            },
            rain_numbers,
        );
        assert!(classes(&temperature_field, &without_a_year).is_err());
        let eleven_parts = rain_described(
            FieldDescription {
                layer_count: YEAR_PART_COUNT as u32 - 1,
                ..rain_field.description().clone()
            },
            Values::U16(vec![
                0;
                (YEAR_PART_COUNT - 1)
                    * rain_field.description().grid().sample_count()
            ]),
        );
        assert!(classes(&temperature_field, &eleven_parts).is_err());
    }

    #[test]
    fn on_earths_calendar_summer_is_april_to_september_or_october_to_march() {
        let winter_months = rome().parts_in_northern_winter();
        let [jan, feb, mar, apr, may, jun, jul, aug, sep, oct, nov, dec] = winter_months;
        assert!(jan && feb && mar && oct && nov && dec);
        assert!(!(apr || may || jun || jul || aug || sep));
    }
}
