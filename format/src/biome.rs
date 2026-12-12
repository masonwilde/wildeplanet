//! What grows on each cell of a planet's land, as a field of kinds.
//!
//! A game generates the plants of its fine detail from a cell's biome, and an erosion on a
//! coarse grid takes from it how strongly roots hold the soil. How deep the roots reach is a
//! field of its own (`root_depth`).

use crate::cube::CubeGrid;
use crate::field::{FieldDescription, StoredType};
use crate::material::named_list;

named_list! {
    /// A biome: the fourteen terrestrial biomes of Olson et al. 2001 under their own names, in
    /// the order Ecoregions 2017 numbers them, then bare rock and ice.
    Biome {
        TropicalMoistBroadleafForests = "tropical and subtropical moist broadleaf forests",
        TropicalDryBroadleafForests = "tropical and subtropical dry broadleaf forests",
        TropicalConiferousForests = "tropical and subtropical coniferous forests",
        TemperateBroadleafMixedForests = "temperate broadleaf and mixed forests",
        TemperateConiferForests = "temperate conifer forests",
        BorealForests = "boreal forests or taiga",
        TropicalGrasslands = "tropical and subtropical grasslands, savannas and shrublands",
        TemperateGrasslands = "temperate grasslands, savannas and shrublands",
        FloodedGrasslands = "flooded grasslands and savannas",
        MontaneGrasslands = "montane grasslands and shrublands",
        Tundra = "tundra",
        MediterraneanForests = "mediterranean forests, woodlands and scrub",
        Deserts = "deserts and xeric shrublands",
        Mangroves = "mangroves",
        RockAndIce = "rock and ice",
    }
}

pub const NAME: &str = "biome";

/// The stored number of a sample whose biome is not known, as over the sea.
pub const NO_DATA: u8 = 0;

/// The stored number of the first biome a field lists, the rest following in order.
const FIRST_STORED_NUMBER: u8 = NO_DATA + 1;

/// What a file says of the field on a grid: one layer of kinds, each biome's name listed in
/// [`Biome::ALL`]'s order.
pub fn description(grid: CubeGrid) -> FieldDescription {
    FieldDescription {
        no_data: Some(f64::from(NO_DATA)),
        category_names: Biome::ALL
            .iter()
            .map(|biome| biome.name().to_owned())
            .collect(),
        ..FieldDescription::plain(NAME, grid, StoredType::U8)
    }
}

/// What a sample of a field of [`description`] stores for a biome, [`NO_DATA`] for none.
pub fn stored_number(biome: Option<Biome>) -> u8 {
    biome.map_or(NO_DATA, |biome| biome as u8 + FIRST_STORED_NUMBER)
}

/// The biome each stored number of a file's field names, by the names the file lists and not
/// by this crate's order, so a file written from another list reads true.
pub struct BiomeNumbers(Vec<Option<Biome>>);

impl BiomeNumbers {
    pub fn new(description: &FieldDescription) -> BiomeNumbers {
        BiomeNumbers(
            description
                .category_names
                .iter()
                .map(|name| Biome::from_name(name))
                .collect(),
        )
    }

    /// The biome a stored number names, none for [`NO_DATA`], for a name this crate does not
    /// know and for a number past the file's list.
    pub fn biome(&self, stored_number: u8) -> Option<Biome> {
        let index = stored_number.checked_sub(FIRST_STORED_NUMBER)?;
        self.0.get(usize::from(index)).copied().flatten()
    }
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
        let biome_of_sample = |sample: usize| {
            (sample % (Biome::ALL.len() + 1))
                .checked_sub(1)
                .map(|index| Biome::ALL[index])
        };
        let field = Field::new(
            description(grid),
            Values::U8(
                (0..grid.sample_count())
                    .map(|sample| stored_number(biome_of_sample(sample)))
                    .collect(),
            ),
        )
        .unwrap();
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer.write_field(&field).unwrap();
        let mut planet = PlanetReader::open(writer.finish().unwrap()).unwrap();
        let field = planet.read_field(NAME).unwrap().unwrap();
        let biome_numbers = BiomeNumbers::new(field.description());
        let Values::U8(stored_numbers) = field.values() else {
            panic!("biomes are not stored as u8");
        };
        for (sample, &stored_number) in stored_numbers.iter().enumerate() {
            assert_eq!(
                biome_numbers.biome(stored_number),
                biome_of_sample(sample),
                "sample {sample}"
            );
            assert_eq!(
                field.value(0, sample).is_none(),
                biome_of_sample(sample).is_none()
            );
        }
    }

    #[test]
    fn a_file_listing_other_names_in_another_order_is_read_by_name() {
        let listed = FieldDescription {
            category_names: ["tundra", "kelp forest", "mangroves"]
                .map(str::to_owned)
                .to_vec(),
            ..description(CubeGrid::new(1))
        };
        let biome_numbers = BiomeNumbers::new(&listed);
        assert_eq!(
            [0, 1, 2, 3, 4].map(|stored_number| biome_numbers.biome(stored_number)),
            [
                None,
                Some(Biome::Tundra),
                None,
                Some(Biome::Mangroves),
                None
            ]
        );
    }
}
