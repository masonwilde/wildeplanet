//! A planet made to test what reads a `.wp` file and not to be played on: noisy ground over a
//! sea at nought, the same few strata under every sample, with a soil where the ground is
//! land, under an orbit, with the climate that orbit and ground give ([`climate`]) and the
//! biome and root depth that climate grows. Its ground comes from no model of a planet.

pub mod climate;

use std::io::{self, Write};

use glam::DVec3;

use self::climate::Climate;
use crate::biome;
use crate::blocks::{BlockId, BlockLayout};
use crate::columns::{ColumnState, RecordedTraits, Stratum, Traits};
use crate::cube::{CubeGrid, Face};
use crate::field::Values;
use crate::ground::{Block, GroundLayout};
use crate::material::{Event, Form, Material, Setting};
use crate::noise;
use crate::orbit::Orbit;
use crate::planet::{Header, PlanetWriter};
use crate::planet_ground::{PlanetGround, cover_with_sea, is_under_sea};
use crate::root_depth;

/// The traits the test planet's strata record.
const RECORDED_TRAITS: RecordedTraits = RecordedTraits {
    stony: true,
    carbon: true,
    rust: false,
};

/// How far over and under the sea the ground reaches, in metres.
const RELIEF_M: f64 = 5_000.0;

/// How many layers of noise the ground is summed from.
const NOISE_OCTAVES: u32 = 5;

/// How many of the widest layer's lattice points lie across the planet's radius.
const NOISE_BASE_FREQUENCY: f64 = 2.0;

/// How many times as strong each layer of noise is as the one before it.
const NOISE_GAIN: f64 = 0.5;

/// The strata under the ground from the top down: a soil weathered from the bed under it
/// unless the ground lies under the sea, two beds laid in a sea, the lower one folded since,
/// and a basement reaching down no one knows how far.
pub fn strata(under_sea: bool) -> Vec<Stratum> {
    let soil = Stratum {
        material: Some(Material::SANDSTONE),
        form: Some(Form::SandyLoam),
        traits: Traits {
            stony: 1,
            carbon: 2,
            rust: 0,
            spare: 0,
        },
        thickness_m: Some(1.0),
        age_my: Some(0.01),
        setting: Some(Setting::Land),
        event: Some(Event::Nothing),
        ..Stratum::default()
    };
    let sandstone = Stratum {
        material: Some(Material::SANDSTONE),
        form: Some(Form::Solid),
        thickness_m: Some(800.0),
        age_my: Some(120.0),
        setting: Some(Setting::Shelf),
        event: Some(Event::Nothing),
        ..Stratum::default()
    };
    let limestone = Stratum {
        material: Some(Material::LIMESTONE),
        form: Some(Form::Solid),
        thickness_m: Some(400.0),
        age_my: Some(200.0),
        setting: Some(Setting::ShallowSea),
        event: Some(Event::Folded),
        event_age_my: Some(150.0),
        ..Stratum::default()
    };
    let basement = Stratum {
        material: Some(Material::GRANITE),
        form: Some(Form::Solid),
        age_my: Some(2_500.0),
        setting: Some(Setting::Craton),
        event: Some(Event::Nothing),
        ..Stratum::default()
    };
    let land_soil = (!under_sea).then_some(soil);
    land_soil
        .into_iter()
        .chain([sandstone, limestone, basement])
        .collect()
}

/// How high the solid ground stands in a direction from the planet's centre, in whole metres
/// over the sea at nought, the same for a seed on every grid.
pub fn solid_elevation_m(direction: DVec3, seed: u32) -> i16 {
    (RELIEF_M
        * noise::fractal_noise(
            direction,
            seed,
            NOISE_OCTAVES,
            NOISE_BASE_FREQUENCY,
            NOISE_GAIN,
        ))
    .round() as i16
}

/// The direction from the planet's centre to each of a grid's cells, in grid order.
fn sample_directions(grid: CubeGrid) -> impl Iterator<Item = DVec3> {
    let cells_per_side = grid.cells_per_side();
    Face::ALL.into_iter().flat_map(move |face| {
        (0..cells_per_side).flat_map(move |row| {
            (0..cells_per_side).map(move |column| grid.sample_direction(face, row, column))
        })
    })
}

/// The test planet of a seed on a grid: [`solid_elevation_m`] at every sample, salt water over
/// what lies under nought, and [`strata`] under all of it, with no bend, erosion or strain
/// known.
pub fn planet(name: &str, seed: u32, radius_m: u32, grid: CubeGrid) -> PlanetGround {
    let solid_elevations_m: Vec<i16> = sample_directions(grid)
        .map(|direction| solid_elevation_m(direction, seed))
        .collect();
    let header = Header {
        name: name.to_owned(),
        seed,
        radius_m,
    };
    let column_under = |sample: usize| {
        (
            ColumnState::default(),
            strata(is_under_sea(solid_elevations_m[sample])),
        )
    };
    PlanetGround::from_solid_elevations(
        header,
        grid,
        RECORDED_TRAITS,
        &solid_elevations_m,
        column_under,
    )
    .expect("the elevations fill the grid")
}

/// The direction to each of a block's cells and how high the solid ground stands there, in
/// the block's order.
fn block_solid_elevations_m(
    block_layout: BlockLayout,
    block: BlockId,
    seed: u32,
) -> impl Iterator<Item = (DVec3, i16)> {
    block_layout.block_cells(block).map(move |(row, column)| {
        let direction = block_layout.grid.sample_direction(block.face, row, column);
        (direction, solid_elevation_m(direction, seed))
    })
}

/// Writes the orbit, the ground [`planet`] holds, the [`Climate`] of the two as a
/// `temperature` and a `rain`, and the `biome` and `root_depth` that climate grows on each of
/// the ground's cells. It holds the climate and the blocks being deflated and never the whole
/// planet, so a grid too wide for memory can be written, up to the blocks a directory lists
/// ([`GroundLayout::new`]). Refuses an orbit [`Climate::new`] refuses.
pub fn write(
    name: &str,
    seed: u32,
    radius_m: u32,
    grid: CubeGrid,
    orbit: &Orbit,
    to: impl Write,
) -> io::Result<()> {
    let header = Header {
        name: name.to_owned(),
        seed,
        radius_m,
    };
    let climate = Climate::new(seed, orbit, grid)?;
    let layout = GroundLayout::new(grid, RECORDED_TRAITS);
    let block_layout = layout.blocks;
    let mut writer = PlanetWriter::begin(to, &header)?;
    writer.write_orbit(orbit)?;
    let mut ground = writer.begin_ground(layout)?;
    let (land_strata, seabed_strata) = (strata(false), strata(true));
    ground.write_every_block(|id: BlockId, block: &mut Block| {
        let mut column = Vec::with_capacity(land_strata.len() + 1);
        for (_, solid_m) in block_solid_elevations_m(block_layout, id, seed) {
            column.clear();
            column.extend_from_slice(if is_under_sea(solid_m) {
                &seabed_strata
            } else {
                &land_strata
            });
            let elevation_m = cover_with_sea(solid_m, &mut column);
            block.push(elevation_m, ColumnState::default(), &column)?;
        }
        Ok(())
    })?;
    ground.finish()?;

    writer.write_field(&climate.temperature_field()?)?;
    writer.write_field(&climate.rain_field()?)?;

    let block_vegetation = |block: BlockId| {
        block_solid_elevations_m(block_layout, block, seed)
            .map(|(direction, solid_m)| climate.vegetation(direction, solid_m))
    };
    let mut biome_writer = writer.begin_field(biome::description(grid))?;
    biome_writer.write_every_block(|block| {
        Ok(Values::U8(
            block_vegetation(block)
                .map(|vegetation| biome::stored_number(vegetation.map(|grown| grown.biome)))
                .collect(),
        ))
    })?;
    biome_writer.finish()?;

    let mut root_depth_writer = writer.begin_field(root_depth::description(grid))?;
    root_depth_writer.write_every_block(|block| {
        Ok(Values::U16(
            block_vegetation(block)
                .map(|vegetation| {
                    root_depth::stored_number(vegetation.map(|grown| grown.root_depth_m))
                })
                .collect(),
        ))
    })?;
    root_depth_writer.finish()?;
    writer.finish().map(drop)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Cursor;

    use super::*;
    use crate::biome::BiomeNumbers;
    use crate::climate::{koppen, rain, temperature};
    use crate::field::tests::assert_within_half_scale;
    use crate::planet::PlanetReader;

    const SEED: u32 = 3;
    const RADIUS_M: u32 = 6_371_000;

    fn test_planet() -> PlanetGround {
        planet("Test", SEED, RADIUS_M, CubeGrid::new(16))
    }

    #[test]
    fn the_ground_is_the_noise_with_soil_on_the_land_and_none_under_the_sea() {
        let planet = test_planet();
        let (mut sea, mut land) = (0, 0);
        for (sample, direction) in sample_directions(planet.grid()).enumerate() {
            let noise_m = solid_elevation_m(direction, SEED);
            assert_eq!(
                planet.solid_elevation_m(sample),
                f32::from(noise_m),
                "sample {sample}"
            );
            let column: Vec<Stratum> = planet.columns().column(sample).strata().collect();
            let has_soil = column
                .iter()
                .any(|stratum| stratum.setting == Some(Setting::Land));
            if noise_m < 0 {
                sea += 1;
                assert_eq!(planet.elevation_m(sample), 0);
                assert_eq!(column[0].material, Some(Material::SALT_WATER));
                assert_eq!(column[1..], strata(true));
                assert!(!has_soil, "soil under the sea at sample {sample}");
            } else {
                land += 1;
                assert_eq!(column, strata(false));
                assert!(has_soil, "no soil on the land at sample {sample}");
            }
        }
        assert!(
            sea > 0 && land > 0,
            "{sea} samples of sea and {land} of land"
        );
    }

    #[test]
    fn a_seed_makes_the_same_planet_again_and_another_seed_another() {
        assert_eq!(test_planet(), test_planet());
        assert_ne!(
            planet("Test", SEED + 1, RADIUS_M, CubeGrid::new(16)),
            test_planet()
        );
    }

    fn test_planet_file(grid: CubeGrid) -> Cursor<Vec<u8>> {
        let mut file = Vec::new();
        write("Test", SEED, RADIUS_M, grid, &Orbit::EARTH, &mut file).unwrap();
        Cursor::new(file)
    }

    #[test]
    fn written_a_block_at_a_time_its_ground_is_the_planet_held_whole() {
        let grid = CubeGrid::new(128);
        let ground = PlanetGround::read(test_planet_file(grid)).unwrap();
        assert!(
            ground == planet("Test", SEED, RADIUS_M, grid),
            "the two grounds differ"
        );
    }

    #[test]
    fn the_land_has_the_biome_and_root_depth_its_climate_grows_and_the_sea_has_neither() {
        let grid = CubeGrid::new(64);
        let climate = Climate::new(SEED, &Orbit::EARTH, grid).unwrap();
        let mut reader = PlanetReader::open(test_planet_file(grid)).unwrap();
        let biome_field = reader.read_field(biome::NAME).unwrap().unwrap();
        let root_depth_field = reader.read_field(root_depth::NAME).unwrap().unwrap();
        let biome_numbers = BiomeNumbers::new(biome_field.description());
        let mut biomes_seen = BTreeSet::new();
        for (sample, direction) in sample_directions(grid).enumerate() {
            let solid_m = solid_elevation_m(direction, SEED);
            let grown = climate.vegetation(direction, solid_m);
            let biome_number = biome_field.values().stored_number(sample) as u8;
            let depth_m = root_depth_field.value(0, sample);
            assert_eq!(grown.is_none(), is_under_sea(solid_m), "sample {sample}");
            assert_eq!(
                biome_numbers.biome(biome_number),
                grown.map(|grown| grown.biome),
                "sample {sample}"
            );
            assert_eq!(depth_m.is_none(), grown.is_none(), "sample {sample}");
            if let (Some(depth_m), Some(grown)) = (depth_m, grown) {
                assert_within_half_scale(depth_m, grown.root_depth_m, root_depth::SCALE_M);
                biomes_seen.insert(biome_number);
            }
        }
        assert!(
            biomes_seen.len() > 3,
            "{} biomes on the land",
            biomes_seen.len()
        );
    }

    #[test]
    fn the_file_says_its_orbit_and_a_year_of_temperature_and_rain_that_class_every_cell() {
        let grid = CubeGrid::new(32);
        let mut reader = PlanetReader::open(test_planet_file(grid)).unwrap();
        assert_eq!(reader.orbit().unwrap(), Some(Orbit::EARTH));
        let temperature_year = reader.read_field(temperature::NAME).unwrap().unwrap();
        let rain_year = reader.read_field(rain::NAME).unwrap().unwrap();
        let classes = koppen::classes(&temperature_year, &rain_year).unwrap();
        assert_eq!(classes.len(), grid.sample_count());
        let groups: BTreeSet<_> = classes
            .iter()
            .map(|class| format!("{:?}", class.expect("every cell has a climate").group()))
            .collect();
        assert!(groups.len() > 2, "only {groups:?}");
    }

    #[test]
    fn a_year_of_too_few_days_is_refused_before_anything_is_written() {
        let few_days = Orbit {
            year_s: 5.0 * Orbit::EARTH.day_s,
            ..Orbit::EARTH
        };
        let mut file = Vec::new();
        let written = write(
            "Test",
            SEED,
            RADIUS_M,
            CubeGrid::new(8),
            &few_days,
            &mut file,
        );
        assert!(written.is_err() && file.is_empty());
    }

    #[test]
    fn nothing_modelled_is_claimed() {
        let planet = test_planet();
        for column in planet.columns().iter() {
            assert_eq!(column.state(), ColumnState::default());
            assert!(column.strata().all(|stratum| stratum.strain.is_none()));
        }
        assert!(!planet.columns().recorded_traits().rust);
    }
}
