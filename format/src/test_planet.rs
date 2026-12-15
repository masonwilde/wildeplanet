//! A planet made to test what reads a `.wp` file and not to be played on: noisy ground over a
//! sea at nought ([`solid_elevation_m`]), the same few beds under every sample, worn, bent and
//! strained as the ground's shape says ([`column`]), with a soil where the ground is land,
//! under an orbit, with the climate that orbit and ground give ([`climate`]) and the biome and
//! root depth that climate grows. Its ground comes from no model of a planet: the wear, the
//! bend and the strain are each worked out from the noise in one direction alone, so they hang
//! together with the ground without anything having been run forward in time.

mod bend;
pub mod climate;
mod relief;
mod soil;
mod strain;
mod wear;

use std::io::{self, Write};

use glam::DVec3;

use self::climate::Climate;
use self::relief::Layer;
pub use self::relief::solid_elevation_m;
use self::strain::{BROAD_LAYER_COUNT, UNSTRAINED};
use crate::biome::{self, Biome};
use crate::blocks::{BlockId, BlockLayout};
use crate::columns::{ColumnState, RecordedTraits, Strain, Stratum};
use crate::cube::{CubeGrid, Face};
use crate::field::Values;
use crate::ground::{Block, GroundLayout};
use crate::material::{Event, Form, Material, Setting};
use crate::orbit::Orbit;
use crate::planet::{Header, PlanetWriter};
use crate::planet_ground::{PlanetGround, cover_with_sea, is_under_sea};
use crate::root_depth;

/// The traits the test planet's strata record.
const RECORDED_TRAITS: RecordedTraits = RecordedTraits {
    stony: true,
    carbon: true,
    rust: true,
};

const EARTH_GRAVITY_M_PER_S2: f64 = 9.81;

/// The densities of the crust and of the mantle it floats on. Remembered as the usual round
/// values.
const CRUST_DENSITY_KG_PER_M3: f64 = 2_700.0;
const MANTLE_DENSITY_KG_PER_M3: f64 = 3_300.0;

/// How long ago the broad ground was built and the rock then there was strained, in millions
/// of years.
const BROAD_GROUND_AGE_MY: f32 = 150.0;

/// How thick the two beds were before any of them was worn off, in metres.
const SANDSTONE_THICKNESS_M: f32 = 800.0;
const LIMESTONE_THICKNESS_M: f32 = 400.0;

/// The step each number of a stored axis is rounded to, coarse enough that neighbouring
/// columns store the same bytes. An axis is of length one to within this.
const STORED_AXIS_STEP: f64 = 1.0 / 64.0;

/// A value to the nearest whole number of steps.
fn round_to_step(value: f64, step: f64) -> f32 {
    let nought_without_a_sign = 0.0;
    ((value / step).round() * step + nought_without_a_sign) as f32
}

/// A value to this many figures.
fn round_to_figures(value: f64, figures: i32) -> f32 {
    if value == 0.0 || !value.is_finite() {
        return value as f32;
    }
    let last_figure = 10f64.powi(value.abs().log10().floor() as i32 - figures + 1);
    ((value / last_figure).round() * last_figure) as f32
}

/// A direction as a bend or a strain stores it.
fn stored_axis(axis: DVec3) -> [f32; 3] {
    axis.to_array()
        .map(|number| round_to_step(number, STORED_AXIS_STEP))
}

/// The rock under ground that has had this much worn off its top, from the top down: what the
/// wear left of two beds laid in a sea, and a basement reaching down no one knows how far. The
/// lower bed and the basement were there when the broad ground was built and carry its
/// strain. The upper bed was laid after and carries none.
fn rock(eroded_thickness_m: f32, older_strain: Strain) -> Vec<Stratum> {
    let strained_then = strain::event(older_strain);
    let strained_age_my = (strained_then != Event::Nothing).then_some(BROAD_GROUND_AGE_MY);
    let sandstone_left_m = (SANDSTONE_THICKNESS_M - eroded_thickness_m).max(0.0);
    let limestone_left_m =
        (LIMESTONE_THICKNESS_M - (eroded_thickness_m - SANDSTONE_THICKNESS_M).max(0.0)).max(0.0);
    let sandstone = Stratum {
        material: Some(Material::SANDSTONE),
        form: Some(Form::Solid),
        thickness_m: Some(sandstone_left_m),
        age_my: Some(120.0),
        setting: Some(Setting::Shelf),
        event: Some(Event::Nothing),
        strain: Some(UNSTRAINED),
        ..Stratum::default()
    };
    let limestone = Stratum {
        material: Some(Material::LIMESTONE),
        form: Some(Form::Solid),
        thickness_m: Some(limestone_left_m),
        age_my: Some(200.0),
        setting: Some(Setting::ShallowSea),
        event: Some(strained_then),
        event_age_my: strained_age_my,
        strain: Some(older_strain),
        ..Stratum::default()
    };
    let basement = Stratum {
        material: Some(Material::GRANITE),
        form: Some(Form::Solid),
        age_my: Some(2_500.0),
        setting: Some(Setting::Craton),
        event: Some(strained_then),
        event_age_my: strained_age_my,
        strain: Some(older_strain),
        ..Stratum::default()
    };
    [sandstone, limestone]
        .into_iter()
        .filter(|bed| bed.thickness_m != Some(0.0))
        .chain([basement])
        .collect()
}

/// The column under the solid ground in a direction from the centre of a planet this large:
/// how fast its top is wearing and how much it has lost ([`wear`]), how its plate is bent
/// ([`bend`]), and its strata from the top down with their strain ([`strain`]), before any
/// sea is put over it. Where a biome grows, the land's, the rock is topped by the soil that
/// wear and that biome leave on it ([`soil`]), if they leave any. But for the soil it is the
/// same for a seed on every grid.
pub fn column(
    direction: DVec3,
    seed: u32,
    radius_m: u32,
    biome: Option<Biome>,
) -> (ColumnState, Vec<Stratum>) {
    let solid_m = solid_elevation_m(direction, seed);
    let is_under_sea = is_under_sea(solid_m);
    let layers: Vec<Layer> = relief::layers(direction, seed, f64::from(radius_m)).collect();
    let slope: DVec3 = layers.iter().map(|layer| layer.slope).sum();
    let broad_slope: DVec3 = layers[..BROAD_LAYER_COUNT as usize]
        .iter()
        .map(|layer| layer.slope)
        .sum();
    let wear = wear::wear(slope.length(), f64::from(solid_m), is_under_sea);
    let older_strain = strain::strain(
        direction,
        relief::broad_elevation_m(direction, seed, BROAD_LAYER_COUNT),
        broad_slope,
    );
    let state = ColumnState {
        bend: Some(bend::bend(direction, &layers)),
        eroded_thickness_m: Some(wear.eroded_thickness_m),
        erosion_rate_m_per_my: Some(wear.erosion_rate_m_per_my),
    };
    let rock = rock(wear.eroded_thickness_m, older_strain);
    let soil = biome.and_then(|biome| {
        soil::soil(
            rock[0].material,
            biome,
            f64::from(wear.erosion_rate_m_per_my),
        )
    });
    (state, soil.into_iter().chain(rock).collect())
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

/// The test planet of a seed on a grid under an orbit: [`solid_elevation_m`] at every sample,
/// salt water over what lies under nought, and its [`column`] under each, with the soil of
/// the biome the orbit's [`Climate`] grows there. Refuses an orbit [`Climate::new`] refuses.
pub fn planet(
    name: &str,
    seed: u32,
    radius_m: u32,
    grid: CubeGrid,
    orbit: &Orbit,
) -> io::Result<PlanetGround> {
    let climate = Climate::new(seed, orbit, grid)?;
    let directions: Vec<DVec3> = sample_directions(grid).collect();
    let solid_elevations_m: Vec<i16> = directions
        .iter()
        .map(|&direction| solid_elevation_m(direction, seed))
        .collect();
    let header = Header {
        name: name.to_owned(),
        seed,
        radius_m,
    };
    let column_under = |sample: usize| {
        let direction = directions[sample];
        let biome = climate.biome(direction, solid_elevations_m[sample]);
        column(direction, seed, radius_m, biome)
    };
    PlanetGround::from_solid_elevations(
        header,
        grid,
        RECORDED_TRAITS,
        &solid_elevations_m,
        column_under,
    )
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
    ground.write_every_block(|id: BlockId, block: &mut Block| {
        for (direction, solid_m) in block_solid_elevations_m(block_layout, id, seed) {
            let biome = climate.biome(direction, solid_m);
            let (state, mut strata) = column(direction, seed, radius_m, biome);
            let elevation_m = cover_with_sea(solid_m, &mut strata);
            block.push(elevation_m, state, &strata)?;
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
    use crate::columns::Traits;
    use crate::field::tests::assert_within_half_scale;
    use crate::planet::PlanetReader;

    const SEED: u32 = 3;
    const RADIUS_M: u32 = 6_371_000;

    fn earth_planet(seed: u32, grid: CubeGrid) -> PlanetGround {
        planet("Test", seed, RADIUS_M, grid, &Orbit::EARTH).unwrap()
    }

    fn test_planet() -> PlanetGround {
        earth_planet(SEED, CubeGrid::new(16))
    }

    fn is_soil(stratum: &Stratum) -> bool {
        stratum.setting == Some(Setting::Land)
    }

    #[test]
    fn the_ground_is_the_noise_over_its_column_with_soil_on_land_alone() {
        let planet = test_planet();
        let climate = Climate::new(SEED, &Orbit::EARTH, planet.grid()).unwrap();
        let (mut sea, mut soiled_land) = (0, 0);
        for (sample, direction) in sample_directions(planet.grid()).enumerate() {
            let noise_m = solid_elevation_m(direction, SEED);
            assert_eq!(
                planet.solid_elevation_m(sample),
                f32::from(noise_m),
                "sample {sample}"
            );
            let column: Vec<Stratum> = planet.columns().column(sample).strata().collect();
            let biome = climate.biome(direction, noise_m);
            let (state, under_the_ground) = super::column(direction, SEED, RADIUS_M, biome);
            assert_eq!(planet.columns().column(sample).state(), state);
            if noise_m < 0 {
                sea += 1;
                assert_eq!(planet.elevation_m(sample), 0);
                assert_eq!(column[0].material, Some(Material::SALT_WATER));
                assert_eq!(column[1..], under_the_ground);
                assert!(
                    !column.iter().any(is_soil),
                    "soil under the sea at sample {sample}"
                );
            } else {
                assert_eq!(column, under_the_ground);
                soiled_land += usize::from(is_soil(&column[0]));
            }
        }
        assert!(
            sea > 0 && soiled_land > 0,
            "{sea} samples of sea and {soiled_land} of land with soil"
        );
    }

    #[test]
    fn a_seed_makes_the_same_planet_again_and_another_seed_another() {
        assert_eq!(test_planet(), test_planet());
        assert_ne!(earth_planet(SEED + 1, CubeGrid::new(16)), test_planet());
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
        assert!(ground == earth_planet(SEED, grid), "the two grounds differ");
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

    /// A planet small enough that its ground is steep: the same heights over a shorter way.
    const SMALL_RADIUS_M: u32 = 166_886;

    fn small_planet_columns() -> impl Iterator<Item = (DVec3, bool, ColumnState, Vec<Stratum>)> {
        let grid = CubeGrid::new(32);
        let climate = Climate::new(SEED, &Orbit::EARTH, grid).unwrap();
        sample_directions(grid).map(move |direction| {
            let solid_m = solid_elevation_m(direction, SEED);
            let biome = climate.biome(direction, solid_m);
            let (state, strata) = column(direction, SEED, SMALL_RADIUS_M, biome);
            (direction, is_under_sea(solid_m), state, strata)
        })
    }

    fn bed_thickness_m(strata: &[Stratum], material: Material) -> f32 {
        strata
            .iter()
            .filter(|stratum| {
                stratum.form == Some(Form::Solid) && stratum.material == Some(material)
            })
            .filter_map(|stratum| stratum.thickness_m)
            .sum()
    }

    #[test]
    fn every_column_says_its_wear_its_bend_and_every_stratums_strain_and_its_rust() {
        let planet = test_planet();
        for column in planet.columns().iter() {
            let state = column.state();
            assert!(state.bend.is_some());
            assert!(state.eroded_thickness_m.is_some() && state.erosion_rate_m_per_my.is_some());
            let ground = column.strata().skip(column.water_strata_count());
            assert!(ground.into_iter().all(|stratum| stratum.strain.is_some()));
        }
        assert!(planet.columns().recorded_traits().rust);
    }

    #[test]
    fn the_land_is_wearing_faster_where_it_is_steeper_and_the_sea_floor_not_at_all() {
        let (mut slowest, mut fastest) = (f32::INFINITY, 0f32);
        for (_, is_under_sea, state, _) in small_planet_columns() {
            let rate = state.erosion_rate_m_per_my.unwrap();
            if is_under_sea {
                assert_eq!((rate, state.eroded_thickness_m), (0.0, Some(0.0)));
            } else {
                assert!(rate > 0.0 && state.eroded_thickness_m.unwrap() > 0.0);
                (slowest, fastest) = (slowest.min(rate), fastest.max(rate));
            }
        }
        assert!(
            fastest > 2.0 * slowest,
            "{slowest} to {fastest} m a million years"
        );
    }

    #[test]
    fn the_beds_are_thinner_by_what_was_worn_off_and_the_steepest_land_has_lost_a_whole_bed() {
        let both_beds_m = SANDSTONE_THICKNESS_M + LIMESTONE_THICKNESS_M;
        let (mut with_sandstone, mut without_sandstone) = (0, 0);
        for (_, is_under_sea, state, strata) in small_planet_columns() {
            let sandstone_m = bed_thickness_m(&strata, Material::SANDSTONE);
            let limestone_m = bed_thickness_m(&strata, Material::LIMESTONE);
            let eroded_m = state.eroded_thickness_m.unwrap();
            assert_eq!(
                sandstone_m + limestone_m,
                (both_beds_m - eroded_m).max(0.0),
                "{eroded_m} m worn off"
            );
            assert!(
                limestone_m == LIMESTONE_THICKNESS_M || sandstone_m == 0.0,
                "the lower bed worn under the upper"
            );
            if !is_under_sea {
                if sandstone_m > 0.0 {
                    with_sandstone += 1;
                } else {
                    without_sandstone += 1;
                }
            }
        }
        assert!(
            with_sandstone > 0 && without_sandstone > 0,
            "{with_sandstone} land columns with sandstone and {without_sandstone} without"
        );
    }

    #[test]
    fn the_soil_is_of_the_rock_the_wear_left_under_it() {
        let mut soil_materials = BTreeSet::new();
        for (_, _, _, strata) in small_planet_columns() {
            if is_soil(&strata[0]) {
                assert_eq!(strata[0].material, strata[1].material);
                assert_eq!(strata[1].form, Some(Form::Solid));
                soil_materials.insert(strata[0].material.map(Material::name));
            }
        }
        assert!(soil_materials.len() > 1, "only {soil_materials:?}");
    }

    #[test]
    fn land_wearing_slower_has_deeper_soil_and_the_fastest_wearing_land_is_bare_rock() {
        let mut soils: Vec<(f32, f32)> = Vec::new();
        let mut fastest_bare = 0f32;
        for (_, is_under_sea, state, strata) in small_planet_columns() {
            let rate = state.erosion_rate_m_per_my.unwrap();
            if is_soil(&strata[0]) {
                soils.push((rate, strata[0].thickness_m.unwrap()));
            } else if !is_under_sea {
                assert_eq!(strata[0].form, Some(Form::Solid));
                fastest_bare = fastest_bare.max(rate);
            }
        }
        soils.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(
            soils.windows(2).all(|pair| pair[0].1 >= pair[1].1),
            "soil deeper on faster wearing land"
        );
        let (slowest, fastest) = (soils[0], soils[soils.len() - 1]);
        assert!(slowest.1 > fastest.1, "{slowest:?} and {fastest:?}");
        assert!(
            fastest_bare > fastest.0,
            "bare at {fastest_bare}, soil at {fastest:?}"
        );
    }

    #[test]
    fn some_land_has_rusted_soil_and_some_has_soil_rich_in_carbon() {
        let soils: Vec<Stratum> = small_planet_columns()
            .map(|(_, _, _, strata)| strata[0])
            .filter(is_soil)
            .collect();
        assert!(soils.iter().any(|soil| soil.traits.rust > 0));
        assert!(soils.iter().any(|soil| soil.traits.rust == 0));
        assert!(soils.iter().any(|soil| soil.traits.carbon == Traits::MAX));
    }

    #[test]
    fn the_older_rock_is_folded_under_high_broad_ground_and_stretched_under_low() {
        let (mut folded, mut stretched) = (0, 0);
        for (_, _, _, strata) in small_planet_columns() {
            let basement = strata.last().unwrap();
            let is_bed_of = |stratum: &&Stratum, material: Material| {
                stratum.form == Some(Form::Solid) && stratum.material == Some(material)
            };
            let limestone = strata
                .iter()
                .find(|stratum| is_bed_of(stratum, Material::LIMESTONE));
            if let Some(limestone) = limestone {
                assert_eq!(
                    (limestone.strain, limestone.event, limestone.event_age_my),
                    (basement.strain, basement.event, basement.event_age_my)
                );
            }
            let younger_rock = strata
                .iter()
                .filter(|stratum| is_bed_of(stratum, Material::SANDSTONE));
            for stratum in younger_rock {
                assert_eq!(stratum.strain, Some(UNSTRAINED));
            }
            match basement.event {
                Some(Event::Folded) => folded += 1,
                Some(Event::Stretched) => stretched += 1,
                other => assert_eq!(
                    (other, basement.strain, basement.event_age_my),
                    (Some(Event::Nothing), Some(UNSTRAINED), None)
                ),
            }
        }
        assert!(
            folded > 0 && stretched > 0,
            "{folded} folded, {stretched} stretched"
        );
    }

    #[test]
    fn a_bends_axis_and_a_strains_lie_in_the_ground_and_are_of_length_one() {
        let rounding = 2.0 * STORED_AXIS_STEP;
        for (direction, _, state, strata) in small_planet_columns() {
            let strain_axis = strata.last().unwrap().strain.unwrap().axis;
            let axes = [
                Some(state.bend.unwrap().axis),
                Some(strain_axis).filter(|_| strata.last().unwrap().strain != Some(UNSTRAINED)),
            ];
            for axis in axes.into_iter().flatten() {
                let axis = DVec3::from(axis.map(f64::from));
                assert!(
                    axis.dot(direction).abs() < rounding,
                    "{axis} out of the ground"
                );
                assert!(
                    (axis.length() - 1.0).abs() < rounding,
                    "{axis} is not of length one"
                );
            }
        }
    }
}
