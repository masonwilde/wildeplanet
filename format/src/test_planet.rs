//! A planet made to test what reads a `.wp` file and not to be played on: noisy ground over a
//! sea at nought ([`solid_elevation_m`]), the beds of one of a few provinces under every
//! sample, worn, bent and strained as the ground's shape says ([`column`]), with a soil where
//! the wear leaves one on the land,
//! under an orbit, with the climate that orbit and ground give ([`climate`]) and the biome and
//! root depth that climate grows. Its ground comes from no model of a planet: the wear, the
//! bend and the strain are each worked out from the noise in one direction alone, so they hang
//! together with the ground without anything having been run forward in time.

mod bend;
mod cell_sides;
mod cliffs;
pub mod climate;
mod landforms;
mod province;
mod relief;
mod ridges;
mod river_routing;
mod soil;
mod strain;
mod summits;
mod wear;

use std::io::{self, Write};

use glam::DVec3;

use self::climate::Climate;
pub use self::landforms::landforms;
use self::province::PROVINCES;
use self::relief::Layer;
pub use self::relief::solid_elevation_m;
pub use self::river_routing::{RoutedWater, routed_water};
use self::strain::BROAD_LAYER_COUNT;
pub use self::summits::point_landforms;
use crate::biome::{self, Biome};
use crate::blocks::{BlockId, BlockLayout};
use crate::columns::{ColumnState, RecordedTraits, Stratum};
use crate::cube::{CubeGrid, Face};
use crate::field::Values;
use crate::ground::{Block, GroundLayout};
use crate::orbit::Orbit;
use crate::planet::{Header, PlanetWriter};
use crate::planet_ground::{PlanetGround, SEA_LEVEL_M};
use crate::root_depth;
use crate::water::DEFAULT_INDEX_CELLS_PER_SIDE;

/// Whether the test planet's sea covers a cell whose solid ground stands this high, in whole
/// metres: every cell under the sea's level is sea, however it is joined to the rest.
pub fn is_under_sea(solid_elevation_m: i16) -> bool {
    solid_elevation_m < SEA_LEVEL_M
}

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

/// The column under the solid ground in a direction from the centre of a planet this large:
/// how fast its top is wearing and how much it has lost ([`wear`]), how its plate is bent
/// ([`bend`]), and from the top down what the wear left of the rock of the place's province
/// ([`province`]) with its strain ([`strain`]), before any sea is put over it. Where a biome
/// grows, the land's, the rock is topped by the soil that wear and that biome leave on it
/// ([`soil`]), if they leave any. The rate of wear, the bend and the strain are worked out
/// from the broad ground alone, the same on every grid. How high the column stands is the
/// grid's, and what it has lost is how far that is under the rock's unworn top
/// ([`relief::unworn_elevation_m`]), so a bed's bottom stands at one height on every grid and
/// under neighbouring cells, less the soil lying on the column.
pub fn column(
    direction: DVec3,
    seed: u32,
    radius_m: u32,
    grid: CubeGrid,
    biome: Option<Biome>,
) -> (ColumnState, Vec<Stratum>) {
    let solid_m = solid_elevation_m(direction, seed, grid);
    let is_under_sea = is_under_sea(solid_m);
    let layers: Vec<Layer> = relief::layers(direction, seed, f64::from(radius_m)).collect();
    let slope: DVec3 = layers.iter().map(|layer| layer.slope).sum();
    let broad_slope: DVec3 = layers[..BROAD_LAYER_COUNT as usize]
        .iter()
        .map(|layer| layer.slope)
        .sum();
    let erosion_rate_m_per_my =
        wear::stored_erosion_rate_m_per_my(slope.length(), f64::from(solid_m), is_under_sea);
    let eroded_thickness_m = wear::stored_eroded_thickness_m(
        relief::unworn_elevation_m(direction, seed),
        f64::from(solid_m),
    );
    let older_strain = strain::strain(
        direction,
        relief::broad_elevation_m(direction, seed, BROAD_LAYER_COUNT),
        broad_slope,
    );
    let state = ColumnState {
        bend: Some(bend::bend(direction, &layers)),
        eroded_thickness_m: Some(eroded_thickness_m),
        erosion_rate_m_per_my: Some(erosion_rate_m_per_my),
    };
    let province = &PROVINCES[province::province_index(direction, seed)];
    let rock = province.rock(eroded_thickness_m, older_strain);
    let soil = biome
        .and_then(|biome| soil::soil(rock[0].material, biome, f64::from(erosion_rate_m_per_my)));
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
/// the sea over what lies under nought ([`is_under_sea`]), and its [`column`] under each, with the soil of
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
        .map(|&direction| solid_elevation_m(direction, seed, grid))
        .collect();
    let header = Header {
        name: name.to_owned(),
        seed,
        radius_m,
    };
    let column_under = |sample: usize| {
        let direction = directions[sample];
        let biome = climate.biome(direction, solid_elevations_m[sample]);
        column(direction, seed, radius_m, grid, biome)
    };
    let is_sea = solid_elevations_m
        .iter()
        .map(|&solid_m| is_under_sea(solid_m))
        .collect();
    PlanetGround::from_solid_elevations(
        header,
        grid,
        RECORDED_TRAITS,
        &solid_elevations_m,
        is_sea,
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
        (
            direction,
            solid_elevation_m(direction, seed, block_layout.grid),
        )
    })
}

/// Writes the orbit, the water [`routed_water`] gives and its `drains_to`, the cliffs, ridges
/// and valley floors [`landforms`] finds and the summits and passes [`point_landforms`] finds
/// on the ridges, the ground
/// [`planet`] holds, the [`Climate`] of the two as a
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
    let index_grid = CubeGrid::new(DEFAULT_INDEX_CELLS_PER_SIDE.min(grid.cells_per_side()));
    let RoutedWater { water, drains_to } = routed_water(seed, radius_m, &climate, grid)?;
    writer.write_water(&water, index_grid)?;
    let landforms = landforms(seed, radius_m, grid);
    writer.write_landforms(&landforms, index_grid)?;
    writer.write_point_landforms(&point_landforms(&landforms, radius_m), index_grid)?;
    writer.write_field(&drains_to)?;
    let mut ground = writer.begin_ground(layout)?;
    ground.write_every_block(|id: BlockId, block: &mut Block| {
        for (direction, solid_m) in block_solid_elevations_m(block_layout, id, seed) {
            let biome = climate.biome(direction, solid_m);
            let (state, strata) = column(direction, seed, radius_m, grid, biome);
            block.push(solid_m, is_under_sea(solid_m), state, &strata)?;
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
    use std::collections::{BTreeMap, BTreeSet};
    use std::io::Cursor;

    use super::*;
    use crate::biome::BiomeNumbers;
    use crate::climate::{koppen, rain, temperature};
    use crate::columns::Traits;
    use crate::field::tests::assert_within_half_scale;
    use crate::material::{Event, Form, Material};
    use crate::planet::PlanetReader;
    use crate::test_planet::strain::UNSTRAINED;

    const SEED: u32 = 3;
    const RADIUS_M: u32 = 6_371_000;

    fn earth_planet(seed: u32, grid: CubeGrid) -> PlanetGround {
        planet("Test", seed, RADIUS_M, grid, &Orbit::EARTH).unwrap()
    }

    fn test_planet() -> PlanetGround {
        earth_planet(SEED, CubeGrid::new(16))
    }

    fn is_soil(stratum: &Stratum) -> bool {
        stratum
            .form
            .is_some_and(|form| form.is_soil() || form.is_loose())
    }

    #[test]
    fn the_ground_is_the_noise_over_its_column_with_the_sea_under_nought_and_soil_on_land_alone() {
        let planet = test_planet();
        let climate = Climate::new(SEED, &Orbit::EARTH, planet.grid()).unwrap();
        let (mut sea, mut soiled_land) = (0, 0);
        for (sample, direction) in sample_directions(planet.grid()).enumerate() {
            let noise_m = solid_elevation_m(direction, SEED, planet.grid());
            assert_eq!(
                planet.solid_elevation_m(sample),
                f32::from(noise_m),
                "sample {sample}"
            );
            let column: Vec<Stratum> = planet.columns().column(sample).strata().collect();
            let biome = climate.biome(direction, noise_m);
            let (state, under_the_ground) =
                super::column(direction, SEED, RADIUS_M, planet.grid(), biome);
            assert_eq!(planet.columns().column(sample).state(), state);
            assert_eq!(planet.elevation_m(sample), noise_m);
            assert_eq!(column, under_the_ground);
            assert_eq!(planet.is_sea(sample), noise_m < 0, "sample {sample}");
            if planet.is_sea(sample) {
                sea += 1;
                assert!(
                    !column.iter().any(is_soil),
                    "soil under the sea at sample {sample}"
                );
            } else {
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
            let solid_m = solid_elevation_m(direction, SEED, grid);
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
            let solid_m = solid_elevation_m(direction, SEED, grid);
            let biome = climate.biome(direction, solid_m);
            let (state, strata) = column(direction, SEED, SMALL_RADIUS_M, grid, biome);
            (direction, is_under_sea(solid_m), state, strata)
        })
    }

    #[test]
    fn every_column_says_its_wear_its_bend_and_every_stratums_strain_and_its_rust() {
        let planet = test_planet();
        for column in planet.columns().iter() {
            let state = column.state();
            assert!(state.bend.is_some());
            assert!(state.eroded_thickness_m.is_some() && state.erosion_rate_m_per_my.is_some());
            assert!(column.strata().all(|stratum| stratum.strain.is_some()));
        }
        assert!(planet.columns().recorded_traits().rust);
    }

    #[test]
    fn the_land_is_wearing_faster_where_it_is_steeper_and_the_sea_floor_not_at_all() {
        let (mut slowest, mut fastest) = (f32::INFINITY, 0f32);
        for (_, is_under_sea, state, _) in small_planet_columns() {
            let rate = state.erosion_rate_m_per_my.unwrap();
            if is_under_sea {
                assert_eq!(rate, 0.0);
            } else {
                assert!(rate > 0.0);
                (slowest, fastest) = (slowest.min(rate), fastest.max(rate));
            }
        }
        assert!(
            fastest > 2.0 * slowest,
            "{slowest} to {fastest} m a million years"
        );
    }

    const FAR_MORE_THAN_THE_STORED_STEP: f64 = 100.0;

    #[test]
    fn a_beds_bottom_stands_as_far_under_the_unworn_top_under_every_column_that_holds_it() {
        let grid = CubeGrid::new(32);
        let mut depths_under_unworn_top_m: BTreeMap<u32, (f64, f64)> = BTreeMap::new();
        let mut worn_thicknesses_m = BTreeSet::new();
        for (direction, _, state, strata) in small_planet_columns() {
            let solid_m = f64::from(solid_elevation_m(direction, SEED, grid));
            let unworn_m = relief::unworn_elevation_m(direction, SEED);
            worn_thicknesses_m.insert(state.eroded_thickness_m.unwrap().to_bits());
            let mut bottom_m = solid_m;
            for stratum in strata.iter().filter(|stratum| !is_soil(stratum)) {
                let Some(thickness_m) = stratum.thickness_m else {
                    break;
                };
                bottom_m -= f64::from(thickness_m);
                let bed = stratum.bed.unwrap().get();
                let depth_m = unworn_m - bottom_m;
                let (least_m, most_m) = depths_under_unworn_top_m
                    .entry(bed)
                    .or_insert((depth_m, depth_m));
                (*least_m, *most_m) = (least_m.min(depth_m), most_m.max(depth_m));
            }
        }
        let worn_m = |bits: &u32| f64::from(f32::from_bits(*bits));
        let least_worn_m = worn_thicknesses_m
            .iter()
            .map(worn_m)
            .fold(f64::INFINITY, f64::min);
        let most_worn_m = worn_thicknesses_m.iter().map(worn_m).fold(0.0, f64::max);
        assert!(
            most_worn_m - least_worn_m
                > FAR_MORE_THAN_THE_STORED_STEP * wear::STORED_THICKNESS_STEP_M,
            "columns worn {least_worn_m} m to {most_worn_m} m, so beds hung from the ground would pass"
        );
        assert!(depths_under_unworn_top_m.len() > PROVINCES.len());
        // Each column's worn thickness is rounded to the stored step, half of it either way,
        // where beds hung from the ground would differ by the columns' worn thicknesses.
        for (bed, (least_m, most_m)) in depths_under_unworn_top_m {
            assert!(
                most_m - least_m <= wear::STORED_THICKNESS_STEP_M,
                "bed {bed} ends {least_m} m to {most_m} m under the unworn top"
            );
        }
    }

    #[test]
    fn the_land_shows_each_provinces_rock_and_the_beds_under_where_the_top_is_worn_off() {
        let mut top_rocks = BTreeSet::new();
        for (_, is_under_sea, _, strata) in small_planet_columns() {
            let top_rock = strata
                .iter()
                .find(|stratum| stratum.form == Some(Form::Solid))
                .and_then(|stratum| stratum.material);
            if !is_under_sea {
                top_rocks.insert(top_rock.map(Material::name));
            }
        }
        assert!(
            top_rocks.len() > PROVINCES.len(),
            "only {top_rocks:?} at the top of the land"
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
