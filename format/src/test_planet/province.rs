//! The rock under the test planet's ground: a few provinces, each with its own beds over its
//! own basement, so that what reads the planet meets more than one kind of rock.
//!
//! A province is not the work of any history. Each has a noise of its own over the whole
//! planet, and a place lies in the province whose noise is the highest there. The beds are
//! lists written here to be believable side by side and no more.

use std::num::NonZeroU32;

use glam::DVec3;

use crate::columns::{Strain, Stratum};
use crate::material::{Event, Form, Material, Setting};
use crate::noise;
use crate::test_planet::strain::{self, UNSTRAINED};

/// How long ago the broad ground was built, in millions of years. Rock older than this was
/// there for it and carries its strain; rock younger was laid after and carries none.
const BROAD_GROUND_AGE_MY: f32 = 150.0;

/// How many of a province noise's lattice points lie across the planet's radius: provinces
/// come out about half a radius wide.
const PROVINCE_FREQUENCY: f64 = 2.0;

/// The layers a province's noise is summed from, each half as strong as the one before, so
/// that a province's edge winds and does not run along the noise's lattice.
const PROVINCE_OCTAVES: u32 = 4;
const PROVINCE_GAIN: f64 = 0.5;

/// What a province's number is multiplied by to make its noise's seed from the planet's.
const PROVINCE_SEED_STEP: u32 = 0x9E37_79B9;

/// A layer of rock as it was laid.
struct Bed {
    material: Material,
    thickness_m: f32,
    age_my: f32,
    setting: Setting,
}

/// The rock a province's beds lie on, reaching down no one knows how far.
struct Basement {
    material: Material,
    age_my: f32,
    setting: Setting,
}

pub(super) struct Province {
    /// From one, and no two provinces' the same: the high half of its beds' numbers.
    number: u16,
    /// From the top down, before anything was worn off.
    beds: &'static [Bed],
    basement: Basement,
}

/// The bits of a bed's number that say which of its province's beds it is.
const BED_BITS: u32 = u16::BITS;

const fn bed(material: Material, thickness_m: f32, age_my: f32, setting: Setting) -> Bed {
    Bed {
        material,
        thickness_m,
        age_my,
        setting,
    }
}

const fn province(
    number: u16,
    beds: &'static [Bed],
    material: Material,
    age_my: f32,
    setting: Setting,
) -> Province {
    Province {
        number,
        beds,
        basement: Basement {
            material,
            age_my,
            setting,
        },
    }
}

/// A platform of beds laid in shallow seas over an old granite.
const PLATFORM: Province = province(
    1,
    &[
        bed(Material::SANDSTONE, 800.0, 120.0, Setting::Shelf),
        bed(Material::LIMESTONE, 400.0, 200.0, Setting::ShallowSea),
    ],
    Material::GRANITE,
    2_500.0,
    Setting::Craton,
);

/// Lavas poured out over a rift's older red beds.
const LAVA_PLAIN: Province = province(
    2,
    &[
        bed(Material::BASALT, 700.0, 60.0, Setting::Rift),
        bed(Material::TUFF, 150.0, 65.0, Setting::Rift),
        bed(Material::CONGLOMERATE, 300.0, 230.0, Setting::Rift),
    ],
    Material::GNEISS,
    1_900.0,
    Setting::Craton,
);

/// An old sea floor's muds, squeezed and cooked into a fold belt.
const FOLD_BELT: Province = province(
    3,
    &[
        bed(Material::SLATE, 500.0, 380.0, Setting::DeepSea),
        bed(Material::QUARTZITE, 200.0, 420.0, Setting::Shelf),
        bed(Material::SCHIST, 900.0, 450.0, Setting::Wedge),
    ],
    Material::MIGMATITE,
    1_100.0,
    Setting::Craton,
);

/// A young chain of volcanoes over the rock scraped up in front of it.
const VOLCANIC_ARC: Province = province(
    4,
    &[
        bed(Material::ANDESITE, 600.0, 20.0, Setting::Arc),
        bed(Material::DACITE, 250.0, 35.0, Setting::Arc),
        bed(Material::GREYWACKE, 700.0, 170.0, Setting::Wedge),
    ],
    Material::GRANODIORITE,
    250.0,
    Setting::Arc,
);

/// A basin that sank and filled: muds over coal over an older sea's dolostone.
const BASIN: Province = province(
    5,
    &[
        bed(Material::SHALE, 600.0, 90.0, Setting::ShallowSea),
        bed(Material::COAL, 30.0, 300.0, Setting::Land),
        bed(Material::SILTSTONE, 350.0, 305.0, Setting::Land),
        bed(Material::DOLOSTONE, 450.0, 350.0, Setting::ShallowSea),
    ],
    Material::TONALITE,
    2_700.0,
    Setting::Craton,
);

/// A slice of old ocean floor pushed up onto the land.
const OCEAN_FLOOR: Province = province(
    6,
    &[
        bed(Material::CHERT, 120.0, 160.0, Setting::DeepSea),
        bed(Material::BASALT, 900.0, 170.0, Setting::Ridge),
        bed(Material::GABBRO, 1_500.0, 172.0, Setting::Ridge),
    ],
    Material::PERIDOTITE,
    175.0,
    Setting::Ridge,
);

pub(super) const PROVINCES: [Province; 6] = [
    PLATFORM,
    LAVA_PLAIN,
    FOLD_BELT,
    VOLCANIC_ARC,
    BASIN,
    OCEAN_FLOOR,
];

/// Which of [`PROVINCES`] a direction from the planet's centre lies in: the one whose noise is
/// the highest there.
pub(super) fn province_index(direction: DVec3, seed: u32) -> usize {
    let strength = |index: usize| {
        let province_seed = seed.wrapping_add(PROVINCE_SEED_STEP.wrapping_mul(index as u32 + 1));
        noise::fractal_noise(
            direction,
            province_seed,
            PROVINCE_OCTAVES,
            PROVINCE_FREQUENCY,
            PROVINCE_GAIN,
        )
    };
    (0..PROVINCES.len())
        .max_by(|&a, &b| strength(a).total_cmp(&strength(b)))
        .expect("there is a province")
}

/// A solid stratum of a rock this old: with the broad ground's strain and its event if it was
/// there when that ground was built, with none if it was laid after.
fn rock_stratum(
    material: Material,
    thickness_m: Option<f32>,
    age_my: f32,
    setting: Setting,
    older_strain: Strain,
    bed: NonZeroU32,
) -> Stratum {
    let strained_then = strain::event(older_strain);
    let was_there = age_my > BROAD_GROUND_AGE_MY;
    let was_strained = was_there && strained_then != Event::Nothing;
    Stratum {
        material: Some(material),
        form: Some(Form::Solid),
        thickness_m,
        age_my: Some(age_my),
        setting: Some(setting),
        event: Some(if was_there {
            strained_then
        } else {
            Event::Nothing
        }),
        event_age_my: was_strained.then_some(BROAD_GROUND_AGE_MY),
        strain: Some(if was_there { older_strain } else { UNSTRAINED }),
        bed: Some(bed),
        ..Stratum::default()
    }
}

impl Province {
    /// The number of the bed this many down from the province's top before anything was worn
    /// off, its basement the one after its last bed. No other bed of any province has it.
    fn bed_number(&self, index_from_top: usize) -> NonZeroU32 {
        let bed_in_province =
            u16::try_from(index_from_top + 1).expect("a province's beds in a u16");
        NonZeroU32::new(u32::from(self.number) << BED_BITS | u32::from(bed_in_province))
            .expect("a bed counted from one")
    }

    /// The province's rock under ground that has had this much worn off its top, from the top
    /// down: what the wear left of its beds, a bed worn away whole left out, and its basement.
    pub(super) fn rock(&self, eroded_thickness_m: f32, older_strain: Strain) -> Vec<Stratum> {
        let mut still_to_wear_m = eroded_thickness_m;
        let mut rock = Vec::with_capacity(self.beds.len() + 1);
        for (index_from_top, bed) in self.beds.iter().enumerate() {
            let left_m = (bed.thickness_m - still_to_wear_m).max(0.0);
            still_to_wear_m = (still_to_wear_m - bed.thickness_m).max(0.0);
            if left_m > 0.0 {
                rock.push(rock_stratum(
                    bed.material,
                    Some(left_m),
                    bed.age_my,
                    bed.setting,
                    older_strain,
                    self.bed_number(index_from_top),
                ));
            }
        }
        rock.push(rock_stratum(
            self.basement.material,
            None,
            self.basement.age_my,
            self.basement.setting,
            older_strain,
            self.bed_number(self.beds.len()),
        ));
        rock
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::cube::{CubeGrid, Face};

    const FOLDED: Strain = Strain {
        log_shortening_along: 0.2,
        log_shortening_across: 0.0,
        axis: [1.0, 0.0, 0.0],
    };

    fn beds_m(province: &Province) -> f32 {
        province.beds.iter().map(|bed| bed.thickness_m).sum()
    }

    fn left_m(rock: &[Stratum]) -> f32 {
        rock.iter().filter_map(|stratum| stratum.thickness_m).sum()
    }

    #[test]
    fn wear_takes_a_provinces_beds_from_the_top_and_leaves_the_basement() {
        for province in &PROVINCES {
            let whole = province.rock(0.0, FOLDED);
            assert_eq!(whole.len(), province.beds.len() + 1);
            let first_bed_m = province.beds[0].thickness_m;
            let worn = province.rock(first_bed_m / 2.0, FOLDED);
            assert_eq!(worn[0].thickness_m, Some(first_bed_m / 2.0));
            assert_eq!(worn[1..], whole[1..], "wear reached under the top bed");
            let one_bed_gone = province.rock(first_bed_m, FOLDED);
            assert_eq!(one_bed_gone, whole[1..]);
            for eroded_m in [0.0, 100.0, 1_000.0, 2_000.0, 10_000.0] {
                let rock = province.rock(eroded_m, FOLDED);
                assert_eq!(left_m(&rock), (beds_m(province) - eroded_m).max(0.0));
                let basement = rock.last().unwrap();
                assert_eq!(basement.material, Some(province.basement.material));
                assert_eq!(basement.thickness_m, None);
            }
        }
    }

    #[test]
    fn rock_there_when_the_broad_ground_was_built_carries_its_strain_and_younger_rock_none() {
        let (mut older, mut younger) = (0, 0);
        for province in &PROVINCES {
            for stratum in province.rock(0.0, FOLDED) {
                if stratum.age_my.unwrap() > BROAD_GROUND_AGE_MY {
                    older += 1;
                    assert_eq!(
                        (stratum.strain, stratum.event, stratum.event_age_my),
                        (Some(FOLDED), Some(Event::Folded), Some(BROAD_GROUND_AGE_MY))
                    );
                } else {
                    younger += 1;
                    assert_eq!(
                        (stratum.strain, stratum.event, stratum.event_age_my),
                        (Some(UNSTRAINED), Some(Event::Nothing), None)
                    );
                }
            }
        }
        assert!(older > 0 && younger > 0);
    }

    #[test]
    fn rock_that_was_not_strained_says_nothing_happened_and_no_age_for_it() {
        for stratum in PLATFORM.rock(0.0, UNSTRAINED) {
            assert_eq!(
                (stratum.event, stratum.event_age_my),
                (Some(Event::Nothing), None)
            );
        }
    }

    #[test]
    fn a_bed_has_one_number_however_much_of_it_is_worn_off_and_no_other_bed_has_it() {
        let mut numbers = BTreeSet::new();
        let mut bed_count = 0;
        for province in &PROVINCES {
            let whole = province.rock(0.0, FOLDED);
            let half_the_top_bed_m = province.beds[0].thickness_m / 2.0;
            let worn = province.rock(half_the_top_bed_m, FOLDED);
            let top_bed_gone = province.rock(province.beds[0].thickness_m, FOLDED);
            let beds = |rock: &[Stratum]| -> Vec<_> {
                rock.iter().map(|stratum| stratum.bed.unwrap()).collect()
            };
            assert_eq!(beds(&worn), beds(&whole));
            assert_eq!(beds(&top_bed_gone), beds(&whole)[1..]);
            bed_count += whole.len();
            numbers.extend(beds(&whole));
        }
        assert_eq!(numbers.len(), bed_count);
    }

    #[test]
    fn a_bed_lies_on_older_rock() {
        for province in &PROVINCES {
            let ages_my: Vec<f32> = province
                .rock(0.0, FOLDED)
                .iter()
                .map(|stratum| stratum.age_my.unwrap())
                .collect();
            assert!(
                ages_my.windows(2).all(|pair| pair[0] < pair[1]),
                "{ages_my:?}"
            );
        }
    }

    #[test]
    fn a_planet_has_every_province_and_a_seed_lays_them_out_its_own_way() {
        let grid = CubeGrid::new(16);
        let side = grid.cells_per_side();
        let layout = |seed: u32| -> Vec<usize> {
            Face::ALL
                .into_iter()
                .flat_map(|face| {
                    (0..side).flat_map(move |row| {
                        (0..side).map(move |column| {
                            province_index(grid.sample_direction(face, row, column), seed)
                        })
                    })
                })
                .collect()
        };
        let found: BTreeSet<usize> = layout(3).into_iter().collect();
        assert_eq!(found.len(), PROVINCES.len(), "only {found:?}");
        assert_ne!(layout(3), layout(4));
    }
}
