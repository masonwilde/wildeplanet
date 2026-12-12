//! A planet made to test what reads a `.wp` file and not to be played on: noisy ground over a
//! sea at nought, and the same few strata under every sample, with a soil where the ground is
//! land. Nothing in it comes from a model of a planet.

use std::io::{self, Write};

use glam::DVec3;

use crate::blocks::BlockId;
use crate::columns::{ColumnState, RecordedTraits, Stratum, Traits};
use crate::cube::{CubeGrid, Face};
use crate::ground::{Block, GroundLayout};
use crate::material::{Event, Form, Material, Setting};
use crate::noise;
use crate::planet::{Header, PlanetWriter};
use crate::planet_ground::{PlanetGround, cover_with_sea, is_under_sea};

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

/// Writes the file [`planet`] writes, byte for byte, holding only the blocks being deflated
/// and never the whole planet, so a grid too wide for memory can be written, up to the blocks
/// a directory lists ([`GroundLayout::new`]).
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
    let mut writer = PlanetWriter::begin(to, &header)?;
    let mut ground = writer.begin_ground(layout.clone())?;
    let (land_strata, seabed_strata) = (strata(false), strata(true));
    ground.write_every_block(|id: BlockId, block: &mut Block| {
        let mut column = Vec::with_capacity(land_strata.len() + 1);
        for (row, column_on_face) in layout.blocks.block_cells(id) {
            let direction = layout
                .blocks
                .grid
                .sample_direction(id.face, row, column_on_face);
            let solid_m = solid_elevation_m(direction, seed);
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
    writer.finish().map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn written_a_block_at_a_time_it_is_the_same_file() {
        let grid = CubeGrid::new(128);
        let (mut whole, mut by_block) = (Vec::new(), Vec::new());
        planet("Test", SEED, RADIUS_M, grid)
            .write(&mut whole)
            .unwrap();
        write("Test", SEED, RADIUS_M, grid, &mut by_block).unwrap();
        assert!(whole == by_block, "the two files differ");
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
