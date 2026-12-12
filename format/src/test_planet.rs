//! A planet made to test what reads a `.wp` file and not to be played on: noisy ground over a
//! sea at nought, the same few strata under every sample, with a soil where the ground is
//! land, and a biome and a root depth read off the land's height. Nothing in it comes from a
//! model of a planet.

use std::io::{self, Write};

use glam::DVec3;

use crate::biome::{self, Biome};
use crate::blocks::{BlockId, BlockLayout};
use crate::columns::{ColumnState, RecordedTraits, Stratum, Traits};
use crate::cube::{CubeGrid, Face};
use crate::field::Values;
use crate::ground::{Block, GroundLayout};
use crate::material::{Event, Form, Material, Setting};
use crate::noise;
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

/// How much height each biome takes before the next begins, in metres.
const BIOME_BAND_M: i16 = 100;

/// How much height the roots keep one depth over, in metres.
const ROOT_DEPTH_BAND_M: i16 = 50;

/// How much deeper the roots reach each band of height, in metres.
const ROOT_DEPTH_STEP_M: f64 = 0.1;

/// How many bands the roots deepen over before they begin from nought again.
const ROOT_DEPTH_STEP_COUNT: i16 = 30;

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

/// The biome of ground standing this high, none under the sea: every biome in turn, a band of
/// height each, and round again.
pub fn biome(solid_elevation_m: i16) -> Option<Biome> {
    if is_under_sea(solid_elevation_m) {
        return None;
    }
    let band = usize::from((solid_elevation_m / BIOME_BAND_M).unsigned_abs());
    Some(Biome::ALL[band % Biome::ALL.len()])
}

/// How deep roots reach under ground standing this high, in metres, none under the sea: a step
/// deeper each band of height, and from nought again after the deepest.
pub fn root_depth_m(solid_elevation_m: i16) -> Option<f64> {
    let step = (solid_elevation_m / ROOT_DEPTH_BAND_M) % ROOT_DEPTH_STEP_COUNT;
    (!is_under_sea(solid_elevation_m)).then(|| f64::from(step) * ROOT_DEPTH_STEP_M)
}

/// How high the solid ground stands at each of a block's cells, in the block's order.
fn block_solid_elevations_m(
    blocks: BlockLayout,
    block: BlockId,
    seed: u32,
) -> impl Iterator<Item = i16> {
    blocks.block_cells(block).map(move |(row, column)| {
        solid_elevation_m(blocks.grid.sample_direction(block.face, row, column), seed)
    })
}

/// Writes the ground [`planet`] holds, then a [`biome`] and a [`root_depth_m`] for each of its
/// cells, holding only the blocks being deflated and never the whole planet, so a grid too wide
/// for memory can be written, up to the blocks a directory lists ([`GroundLayout::new`]).
pub fn write(
    name: &str,
    seed: u32,
    radius_m: u32,
    grid: CubeGrid,
    to: impl Write,
) -> io::Result<()> {
    let header = Header {
        name: name.to_owned(),
        seed,
        radius_m,
    };
    let layout = GroundLayout::new(grid, RECORDED_TRAITS);
    let blocks = layout.blocks;
    let mut writer = PlanetWriter::begin(to, &header)?;
    let mut ground = writer.begin_ground(layout)?;
    let (land_strata, seabed_strata) = (strata(false), strata(true));
    ground.write_every_block(|id: BlockId, block: &mut Block| {
        let mut column = Vec::with_capacity(land_strata.len() + 1);
        for solid_m in block_solid_elevations_m(blocks, id, seed) {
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

    let mut biomes = writer.begin_field(biome::description(grid))?;
    biomes.write_every_block(|block| {
        Ok(Values::U8(
            block_solid_elevations_m(blocks, block, seed)
                .map(|solid_m| biome::stored(biome(solid_m)))
                .collect(),
        ))
    })?;
    biomes.finish()?;

    let mut root_depths = writer.begin_field(root_depth::description(grid))?;
    root_depths.write_every_block(|block| {
        Ok(Values::U16(
            block_solid_elevations_m(blocks, block, seed)
                .map(|solid_m| root_depth::stored(root_depth_m(solid_m)))
                .collect(),
        ))
    })?;
    root_depths.finish()?;
    writer.finish().map(drop)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::io::Cursor;

    use super::*;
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

    fn written(grid: CubeGrid) -> Cursor<Vec<u8>> {
        let mut file = Vec::new();
        write("Test", SEED, RADIUS_M, grid, &mut file).unwrap();
        Cursor::new(file)
    }

    #[test]
    fn written_a_block_at_a_time_its_ground_is_the_planet_held_whole() {
        let grid = CubeGrid::new(128);
        let ground = PlanetGround::read(written(grid)).unwrap();
        assert!(
            ground == planet("Test", SEED, RADIUS_M, grid),
            "the two grounds differ"
        );
    }

    #[test]
    fn the_land_has_a_biome_and_a_root_depth_by_its_height_and_the_sea_has_neither() {
        let grid = CubeGrid::new(128);
        let mut reader = PlanetReader::open(written(grid)).unwrap();
        let biomes = reader.read_field(biome::NAME).unwrap().unwrap();
        let root_depths = reader.read_field(root_depth::NAME).unwrap().unwrap();
        let biomes_by_number = biome::biomes_by_number(biomes.description());
        let mut biomes_seen = BTreeSet::new();
        let mut root_depths_seen = BTreeSet::new();
        for (sample, direction) in sample_directions(grid).enumerate() {
            let solid_m = solid_elevation_m(direction, SEED);
            let number = biomes.values().raw_value(sample) as usize;
            let depth_m = root_depths.value(0, sample);
            assert_eq!(biomes_by_number[number], biome(solid_m), "sample {sample}");
            assert_eq!(depth_m.is_none(), is_under_sea(solid_m), "sample {sample}");
            if let (Some(depth_m), Some(expected_m)) = (depth_m, root_depth_m(solid_m)) {
                assert!(
                    (depth_m - expected_m).abs() < ROOT_DEPTH_STEP_M / 2.0,
                    "{depth_m} m of roots for {expected_m} at sample {sample}"
                );
                biomes_seen.insert(number);
                root_depths_seen.insert(root_depth::stored(Some(depth_m)));
            }
        }
        assert!(
            biomes_seen.len() > 1 && root_depths_seen.len() > 1,
            "{} biomes and {} root depths on the land",
            biomes_seen.len(),
            root_depths_seen.len()
        );
    }

    #[test]
    fn height_gives_each_biome_and_each_root_depth_its_band_and_begins_again() {
        assert_eq!(biome(-1), None);
        assert_eq!(root_depth_m(-1), None);
        assert_eq!(biome(0), Some(Biome::ALL[0]));
        assert_eq!(biome(BIOME_BAND_M - 1), Some(Biome::ALL[0]));
        assert_eq!(biome(BIOME_BAND_M), Some(Biome::ALL[1]));
        let biome_count = Biome::ALL.len() as i16;
        assert_eq!(biome(BIOME_BAND_M * biome_count), Some(Biome::ALL[0]));
        assert_eq!(root_depth_m(0), Some(0.0));
        assert_eq!(root_depth_m(ROOT_DEPTH_BAND_M), Some(ROOT_DEPTH_STEP_M));
        assert_eq!(
            root_depth_m(ROOT_DEPTH_BAND_M * ROOT_DEPTH_STEP_COUNT),
            Some(0.0)
        );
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
