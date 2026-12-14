//! What grows under a climate and how deep it roots: a biome and a root depth for each
//! Köppen-Geiger class.
//!
//! The biomes are this module's own judgement, since Olson's are drawn from what grows and no
//! paper sorts climates into them. Mangroves and flooded grasslands come of tides and standing
//! water and are never given. The root depths are the depths holding 95 % of roots that Schenk
//! and Jackson 2002 give by vegetation type (Ecological Monographs 72, 311-328, table 4, read
//! 2026-12-14), each class taking the type nearest it.

use crate::biome::Biome;
use crate::climate::koppen::{Class, Group, Year};

/// Schenk and Jackson's depth holding 95 % of roots under each vegetation type, in metres.
mod root_depth_m {
    pub(super) const TUNDRA: f64 = 0.29;
    pub(super) const BOREAL_FOREST: f64 = 0.58;
    pub(super) const COOL_TEMPERATE_FOREST: f64 = 1.04;
    pub(super) const WARM_TEMPERATE_FOREST: f64 = 1.21;
    pub(super) const MEADOWS_IN_THE_FOREST_ZONE: f64 = 0.40;
    pub(super) const SEMI_ARID_STEPPE: f64 = 1.20;
    pub(super) const MEDITERRANEAN_SHRUBLAND: f64 = 1.71;
    pub(super) const DESERT: f64 = 1.12;
    pub(super) const DRY_TROPICAL_SAVANNA: f64 = 1.44;
    pub(super) const HUMID_TROPICAL_SAVANNA: f64 = 0.94;
    pub(super) const TROPICAL_DECIDUOUS_FOREST: f64 = 0.95;
    pub(super) const TROPICAL_EVERGREEN_FOREST: f64 = 0.91;
    /// Nothing roots in lasting ice.
    pub(super) const ICE: f64 = 0.0;
}

/// What grows on a cell and how deep it roots, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vegetation {
    pub biome: Biome,
    pub root_depth_m: f64,
}

/// What grows under a class of climate.
fn class_vegetation(class: Class) -> Vegetation {
    use Biome::*;
    use Class::*;
    use root_depth_m::*;
    let (biome, root_depth_m) = match class {
        Af | Am => (TropicalMoistBroadleafForests, TROPICAL_EVERGREEN_FOREST),
        Aw => (TropicalGrasslands, HUMID_TROPICAL_SAVANNA),
        BWh | BWk => (Deserts, DESERT),
        BSh => (TropicalGrasslands, DRY_TROPICAL_SAVANNA),
        BSk => (TemperateGrasslands, SEMI_ARID_STEPPE),
        Csa | Csb | Csc => (MediterraneanForests, MEDITERRANEAN_SHRUBLAND),
        Cwa => (TropicalDryBroadleafForests, TROPICAL_DECIDUOUS_FOREST),
        Cwb => (TropicalConiferousForests, WARM_TEMPERATE_FOREST),
        Cwc => (MontaneGrasslands, MEADOWS_IN_THE_FOREST_ZONE),
        Cfa => (TemperateBroadleafMixedForests, WARM_TEMPERATE_FOREST),
        Cfb | Dwa | Dwb | Dfa | Dfb => (TemperateBroadleafMixedForests, COOL_TEMPERATE_FOREST),
        Cfc | Dsa | Dsb => (TemperateConiferForests, COOL_TEMPERATE_FOREST),
        Dsc | Dsd | Dwc | Dwd | Dfc | Dfd => (BorealForests, BOREAL_FOREST),
        ET => (Tundra, TUNDRA),
        EF => (RockAndIce, ICE),
    };
    Vegetation {
        biome,
        root_depth_m,
    }
}

/// What grows where the year at the ground is `ground_year` and the year at sea level under
/// it `sea_level_year`. Ground too cold for trees only by its height, where the sea under it
/// would not be polar, is montane grassland and no tundra.
pub(super) fn vegetation(ground_year: &Year, sea_level_year: &Year) -> Vegetation {
    let class = ground_year.class();
    if class == Class::ET && sea_level_year.class().group() != Group::Polar {
        return Vegetation {
            biome: Biome::MontaneGrasslands,
            root_depth_m: root_depth_m::MEADOWS_IN_THE_FOREST_ZONE,
        };
    }
    class_vegetation(class)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::climate::YEAR_PART_COUNT;

    fn year(celsius: f64, rain_mm_per_day: f64) -> Year {
        Year {
            celsius: [celsius; YEAR_PART_COUNT],
            rain_mm_per_day: [rain_mm_per_day; YEAR_PART_COUNT],
            first_start_year_fraction: 0.0,
        }
    }

    #[test]
    fn every_class_has_a_biome_and_roots_only_ice_has_none() {
        for &class in Class::ALL {
            let vegetation = class_vegetation(class);
            assert_eq!(
                vegetation.root_depth_m == 0.0,
                vegetation.biome == Biome::RockAndIce,
                "{class:?}"
            );
            assert_eq!(vegetation.biome == Biome::RockAndIce, class == Class::EF);
        }
    }

    #[test]
    fn a_wet_hot_year_grows_forest_a_dry_one_desert_and_a_frozen_one_nothing() {
        let wet_hot = year(26.0, 8.0);
        assert_eq!(
            vegetation(&wet_hot, &wet_hot).biome,
            Biome::TropicalMoistBroadleafForests
        );
        let dry_hot = year(26.0, 0.1);
        assert_eq!(vegetation(&dry_hot, &dry_hot).biome, Biome::Deserts);
        let frozen = year(-20.0, 1.0);
        assert_eq!(vegetation(&frozen, &frozen).biome, Biome::RockAndIce);
    }

    #[test]
    fn ground_cold_by_its_height_is_montane_and_ground_cold_by_its_latitude_tundra() {
        let cold = year(5.0, 2.0);
        let warm_below = year(22.0, 2.0);
        assert_eq!(
            vegetation(&cold, &warm_below).biome,
            Biome::MontaneGrasslands
        );
        assert_eq!(vegetation(&cold, &cold).biome, Biome::Tundra);
    }
}
