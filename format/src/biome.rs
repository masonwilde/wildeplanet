//! What grows on each cell of a planet's land, as a field of kinds.
//!
//! A game generates the plants of its fine detail from a cell's biome, and an erosion on a
//! coarse grid takes from it how strongly roots hold the soil. How deep the roots reach is a
//! field of its own (`root_depth`).

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, StoredType};
use crate::material::named_list;

named_list! {
    /// A biome: the fourteen terrestrial biomes of Olson et al. 2001 in the order Ecoregions
    /// 2017 numbers them, then bare rock and ice.
    Biome {
        TropicalMoistBroadleafForest = "tropical moist broadleaf forest",
        TropicalDryBroadleafForest = "tropical dry broadleaf forest",
        TropicalConiferForest = "tropical conifer forest",
        TemperateBroadleafMixedForest = "temperate broadleaf and mixed forest",
        TemperateConiferForest = "temperate conifer forest",
        BorealForest = "boreal forest",
        TropicalGrasslandSavanna = "tropical grassland and savanna",
        TemperateGrasslandSavanna = "temperate grassland and savanna",
        FloodedGrassland = "flooded grassland",
        MontaneGrassland = "montane grassland",
        Tundra = "tundra",
        MediterraneanWoodlandScrub = "mediterranean woodland and scrub",
        DesertXericShrubland = "desert and xeric shrubland",
        Mangrove = "mangrove",
        RockAndIce = "rock and ice",
    }
}

pub const NAME: &str = "biome";

/// The stored number of a sample whose biome is not known, as over the sea.
pub const NOT_KNOWN: u8 = 0;

/// What a file says of the field on a grid: one layer of kinds, each biome's name listed from
/// 1 up in [`Biome::ALL`]'s order.
pub fn description(grid: CubeGrid) -> FieldDescription {
    FieldDescription {
        no_data: Some(f64::from(NOT_KNOWN)),
        category_names: Biome::ALL
            .iter()
            .map(|biome| biome.name().to_owned())
            .collect(),
        ..FieldDescription::plain(NAME, grid, StoredType::U8)
    }
}

/// What a sample of a field of [`description`] stores for a biome, or for one not known.
pub fn stored(biome: Option<Biome>) -> u8 {
    biome.map_or(NOT_KNOWN, |biome| biome as u8 + 1)
}

/// The biome each stored number of a file's field names, by the names the file lists and not
/// by this crate's order, so a file written from another list reads true. Nought and a name
/// this crate does not know are none, and so is a number past the vector's end.
pub fn biomes_by_number(description: &FieldDescription) -> Vec<Option<Biome>> {
    std::iter::once(None)
        .chain(
            description
                .category_names
                .iter()
                .map(|name| Biome::from_name(name)),
        )
        .collect()
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Cursor;

    use super::*;
    use crate::field::{Field, Values};
    use crate::planet::tests::header;
    use crate::planet::{PlanetReader, PlanetWriter};

    #[test]
    fn every_biome_is_found_by_its_own_name_and_no_two_share_one() {
        for &biome in Biome::ALL {
            assert_eq!(Biome::from_name(biome.name()), Some(biome));
        }
        let names: BTreeSet<&str> = Biome::ALL.iter().map(|biome| biome.name()).collect();
        assert_eq!(names.len(), Biome::ALL.len(), "two biomes share a name");
        assert_eq!(Biome::from_name("kelp forest"), None);
    }

    #[test]
    fn biomes_written_to_a_file_read_back_and_the_sea_has_none() {
        let grid = CubeGrid::new(4);
        let biome_at = |sample: usize| {
            (sample % (Biome::ALL.len() + 1))
                .checked_sub(1)
                .map(|at| Biome::ALL[at])
        };
        let field = Field::new(
            description(grid),
            Values::U8(
                (0..grid.sample_count())
                    .map(|sample| stored(biome_at(sample)))
                    .collect(),
            ),
        )
        .unwrap();
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer.write_field(&field).unwrap();
        let mut planet = PlanetReader::open(writer.finish().unwrap()).unwrap();
        let field = planet.read_field(NAME).unwrap().unwrap();
        let biomes = biomes_by_number(field.description());
        let Values::U8(numbers) = field.values() else {
            panic!("biomes are not stored as u8");
        };
        for (sample, &number) in numbers.iter().enumerate() {
            assert_eq!(
                biomes[usize::from(number)],
                biome_at(sample),
                "sample {sample}"
            );
            assert_eq!(field.value(0, sample).is_none(), biome_at(sample).is_none());
        }
    }

    #[test]
    fn a_file_listing_other_names_in_another_order_is_read_by_name() {
        let listed = FieldDescription {
            category_names: ["tundra", "kelp forest", "mangrove"]
                .map(str::to_owned)
                .to_vec(),
            ..description(CubeGrid::new(1))
        };
        assert_eq!(
            biomes_by_number(&listed),
            [None, Some(Biome::Tundra), None, Some(Biome::Mangrove)]
        );
    }
}
