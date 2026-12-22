//! The test planet's solid ground: broad layers of noise summed, the same on every grid, and
//! under them finer layers of detail down to the finest a grid carries, rough on high ground
//! and gentle by the sea. How each broad layer slopes and curves where a direction meets the
//! planet's surface is what the wear, the bend and the strain are worked out from.

use std::f64::consts::PI;

use glam::{DMat3, DVec3};

use crate::cube::CubeGrid;
use crate::noise;

/// How far over and under the sea the broad ground reaches, in metres. A knob.
const RELIEF_M: f64 = 7_000.0;

/// How many layers of noise the broad ground is summed from.
const BROAD_OCTAVES: u32 = 5;

/// How many of the widest layer's lattice points lie across the planet's radius.
const NOISE_BASE_FREQUENCY: f64 = 2.0;

/// How many times as strong each layer of noise is as the one before it.
const NOISE_GAIN: f64 = 0.5;

/// How many steps of a layer's lattice one swing of it up and down again takes, the shortest
/// a lattice carries.
const LATTICE_STEPS_PER_WAVELENGTH: f64 = 2.0;

/// How many times as strong a layer of detail is on the highest ground as the broad layers'
/// ladder of strengths would make it. A knob. With [`PLAINS_ROUGHNESS`], at 333,772 m and
/// 16,384 cells a face, ground over 3,000 m has a median slope between neighbouring cells of
/// 16° and land under 1,000 m one of 3° (measured with `relief_summary`). The slopes scale
/// inversely with the radius, since the heights do not change with it.
const DETAIL_STRENGTH: f64 = 6.0;

/// The share of its full strength the detail has on ground at the sea and under it. A knob.
const PLAINS_ROUGHNESS: f64 = 0.05;

/// How high the broad ground stands where the detail has its full strength, in metres. A knob.
const MOUNTAIN_HEIGHT_M: f64 = 3_000.0;

/// How high the solid ground stands in a direction from the planet's centre, in whole metres
/// over the sea at nought: the broad ground, the same for a seed on every grid, with the
/// detail this grid carries ([`octave_count`]).
pub fn solid_elevation_m(direction: DVec3, seed: u32, grid: CubeGrid) -> i16 {
    let broad_m = broad_elevation_m(direction, seed, BROAD_OCTAVES);
    let detail_m: f64 = (BROAD_OCTAVES..octave_count(grid))
        .map(|octave| layer_elevation_m(direction, seed, octave))
        .sum();
    let rounded_m = (broad_m + detail_m * DETAIL_STRENGTH * roughness(broad_m)).round();
    rounded_m.clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

/// How high the top of the rock stood in a direction before anything was worn off it, in
/// metres over the sea at nought: the broad ground with every layer of detail at its highest,
/// the layers no grid carries with them. It is the same for a seed on every grid, and no
/// grid's ground stands over it by more than the rounding of a height to a whole metre.
pub(super) fn unworn_elevation_m(direction: DVec3, seed: u32) -> f64 {
    let broad_m = broad_elevation_m(direction, seed, BROAD_OCTAVES);
    // Each layer is `NOISE_GAIN` as strong as the one before, without end.
    let highest_detail_m = layer_strength_m(BROAD_OCTAVES) / (1.0 - NOISE_GAIN);
    broad_m + highest_detail_m * DETAIL_STRENGTH * roughness(broad_m)
}

/// How many layers of noise a grid's ground is summed from: every layer that swings over two
/// of its cells or more, and never fewer than the broad layers. A layer finer than that would
/// only flicker from cell to cell.
pub(super) fn octave_count(grid: CubeGrid) -> u32 {
    // A layer's wavelength over a cell's width is the same at every radius: the widest layer
    // swings over one radius and a face is a quarter turn wide.
    let widest_wavelength_cells = f64::from(grid.cells_per_side()) * 2.0 / PI;
    let mut count = 1;
    while widest_wavelength_cells / noise::LACUNARITY.powi(count as i32) >= MIN_WAVELENGTH_CELLS {
        count += 1;
    }
    count.max(BROAD_OCTAVES)
}

/// The fewest cells a layer of detail swings over, the least a grid shows as a rise and a fall.
const MIN_WAVELENGTH_CELLS: f64 = 2.0;

/// How strong a layer of noise is in the broad ladder, in metres for a value of one.
fn layer_strength_m(octave: u32) -> f64 {
    let broad_strength: f64 = (0..BROAD_OCTAVES)
        .map(|octave| NOISE_GAIN.powi(octave as i32))
        .sum();
    RELIEF_M * NOISE_GAIN.powi(octave as i32) / broad_strength
}

/// The share of its full strength the detail has on broad ground this high: [`PLAINS_ROUGHNESS`]
/// at the sea and under it, rising smoothly to all of it at [`MOUNTAIN_HEIGHT_M`].
fn roughness(broad_m: f64) -> f64 {
    let rise = (broad_m / MOUNTAIN_HEIGHT_M).clamp(0.0, 1.0);
    PLAINS_ROUGHNESS + (1.0 - PLAINS_ROUGHNESS) * rise * rise * (3.0 - 2.0 * rise)
}

/// One layer of the ground's noise at one place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layer {
    /// How far along the ground one swing of the layer up and down again reaches.
    pub wavelength_m: f64,
    /// Metres up a metre along, pointing uphill along the ground.
    pub slope: DVec3,
    /// The layer's second derivatives along the ground, a metre up a metre along a metre
    /// along: what it gives two directions lying in the ground is how fast the slope along
    /// one grows along the other.
    pub curvature_per_m: DMat3,
}

/// How each broad layer of the ground lies in a direction from the centre of a planet this
/// large, the widest first. Summed, they are how [`broad_elevation_m`] of all the broad layers
/// lies.
pub(super) fn layers(direction: DVec3, seed: u32, radius_m: f64) -> impl Iterator<Item = Layer> {
    let along_ground = DMat3::IDENTITY - outer_product(direction, direction);
    noise::fractal_noise_layers(
        direction,
        seed,
        BROAD_OCTAVES,
        NOISE_BASE_FREQUENCY,
        NOISE_GAIN,
    )
    .map(move |layer| {
        let noise::Derivatives { gradient, hessian } = layer.derivatives;
        // Along a great circle through the direction a position turns toward the centre as
        // fast as it moves, which takes the gradient's outward part off every second
        // derivative along the ground.
        let outward = gradient.dot(direction);
        let curvature_per_rad = along_ground * hessian * along_ground - along_ground * outward;
        Layer {
            wavelength_m: LATTICE_STEPS_PER_WAVELENGTH * radius_m / layer.frequency,
            slope: along_ground * gradient * (RELIEF_M / radius_m),
            curvature_per_m: curvature_per_rad * (RELIEF_M / (radius_m * radius_m)),
        }
    })
}

/// The height of the ground's first few layers alone, the widest, in metres over nought.
pub(super) fn broad_elevation_m(direction: DVec3, seed: u32, layer_count: u32) -> f64 {
    (0..layer_count)
        .map(|octave| layer_elevation_m(direction, seed, octave))
        .sum()
}

/// The height one layer of noise adds in a direction, in metres, at its strength in the broad
/// ladder.
fn layer_elevation_m(direction: DVec3, seed: u32, octave: u32) -> f64 {
    let frequency = NOISE_BASE_FREQUENCY * noise::LACUNARITY.powi(octave as i32);
    layer_strength_m(octave) * noise::value_noise(direction * frequency, seed.wrapping_add(octave))
}

fn outer_product(one: DVec3, other: DVec3) -> DMat3 {
    DMat3::from_cols(one * other.x, one * other.y, one * other.z)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: u32 = 3;
    const RADIUS_M: f64 = 166_886.0;

    /// Directions none of which lies on a plane of the noise's lattice, where a difference
    /// across it does not see the one-sided second derivative.
    fn directions() -> impl Iterator<Item = DVec3> {
        (0..60).map(|n| {
            let t = f64::from(n) * 0.61 + 0.37;
            DVec3::new(t.sin(), (t * 1.3).cos(), (t * 0.7).sin() + 0.2).normalize()
        })
    }

    fn unrounded_elevation_m(direction: DVec3) -> f64 {
        broad_elevation_m(direction, SEED, BROAD_OCTAVES)
    }

    fn whole_slope(direction: DVec3) -> DVec3 {
        layers(direction, SEED, RADIUS_M)
            .map(|layer| layer.slope)
            .sum()
    }

    fn whole_curvature_per_m(direction: DVec3) -> DMat3 {
        layers(direction, SEED, RADIUS_M)
            .map(|layer| layer.curvature_per_m)
            .sum()
    }

    #[test]
    fn the_layers_slopes_summed_are_how_the_ground_rises_over_a_short_walk() {
        let walk_m = 1.0;
        for direction in directions() {
            let slope = whole_slope(direction);
            let (east, north) = direction.any_orthonormal_pair();
            for along in [east, north] {
                let ahead = (direction + along * (walk_m / RADIUS_M)).normalize();
                let behind = (direction - along * (walk_m / RADIUS_M)).normalize();
                let rise =
                    (unrounded_elevation_m(ahead) - unrounded_elevation_m(behind)) / (2.0 * walk_m);
                assert!(
                    (slope.dot(along) - rise).abs() < 1e-6 * (1.0 + rise.abs()),
                    "{} against {rise}",
                    slope.dot(along)
                );
            }
            assert!(
                slope.dot(direction).abs() < 1e-12,
                "a slope out of the ground"
            );
        }
    }

    #[test]
    fn the_layers_curvatures_summed_are_how_the_slope_grows_over_a_short_walk() {
        let walk_m = 10.0;
        for direction in directions() {
            let curvature_per_m = whole_curvature_per_m(direction);
            let (east, north) = direction.any_orthonormal_pair();
            for along in [east, north] {
                let ahead = (direction + along * (walk_m / RADIUS_M)).normalize();
                let behind = (direction - along * (walk_m / RADIUS_M)).normalize();
                let growth = (unrounded_elevation_m(ahead) + unrounded_elevation_m(behind)
                    - 2.0 * unrounded_elevation_m(direction))
                    / (walk_m * walk_m);
                let curvature = along.dot(curvature_per_m * along);
                // A walk that crosses a lattice plane meets the jump in the noise's second
                // derivatives, so only the sign and the size are held to.
                assert!(
                    (curvature - growth).abs() < 0.05 * (curvature.abs() + growth.abs()) + 1e-12,
                    "{curvature} against {growth}"
                );
            }
        }
    }

    #[test]
    fn a_layer_twice_as_fine_swings_in_half_the_distance() {
        let wavelengths_m: Vec<f64> = layers(DVec3::X, SEED, RADIUS_M)
            .map(|layer| layer.wavelength_m)
            .collect();
        assert_eq!(wavelengths_m.len(), BROAD_OCTAVES as usize);
        assert_eq!(wavelengths_m[0], RADIUS_M);
        assert!(
            wavelengths_m
                .windows(2)
                .all(|pair| pair[1] == pair[0] / 2.0)
        );
    }

    #[test]
    fn a_grid_carries_every_layer_that_swings_over_two_of_its_cells_and_no_finer() {
        for cells_per_side in [256, 1_000, 4_096, 16_384] {
            let count = octave_count(CubeGrid::new(cells_per_side));
            let widest_wavelength_cells = f64::from(cells_per_side) * 2.0 / PI;
            let wavelength_cells = |octave: u32| widest_wavelength_cells / 2f64.powi(octave as i32);
            assert!(count > BROAD_OCTAVES, "no detail at {cells_per_side}");
            assert!(wavelength_cells(count - 1) >= MIN_WAVELENGTH_CELLS);
            assert!(wavelength_cells(count) < MIN_WAVELENGTH_CELLS);
        }
        assert_eq!(octave_count(CubeGrid::new(16)), BROAD_OCTAVES);
    }

    #[test]
    fn a_grid_too_coarse_for_detail_has_the_broad_ground_alone_and_a_finer_one_more() {
        let coarse = CubeGrid::new(16);
        let fine = CubeGrid::new(16_384);
        let mut differs = 0;
        for direction in directions() {
            let broad_m = broad_elevation_m(direction, SEED, BROAD_OCTAVES).round() as i16;
            assert_eq!(solid_elevation_m(direction, SEED, coarse), broad_m);
            differs += usize::from(solid_elevation_m(direction, SEED, fine) != broad_m);
        }
        assert!(differs > 0, "the fine grid has no detail");
    }

    #[test]
    fn the_detail_is_rougher_on_high_ground_than_by_the_sea() {
        let fine = CubeGrid::new(16_384);
        let (mut by_the_sea, mut high) = (Vec::new(), Vec::new());
        for n in 0..20_000 {
            let t = f64::from(n) * 0.0137 + 0.37;
            let direction =
                DVec3::new(t.sin(), (t * 1.31).cos(), (t * 0.71).sin() + 0.2).normalize();
            let broad_m = broad_elevation_m(direction, SEED, BROAD_OCTAVES);
            let detail_m = (f64::from(solid_elevation_m(direction, SEED, fine)) - broad_m).abs();
            if (0.0..MOUNTAIN_HEIGHT_M / 10.0).contains(&broad_m) {
                by_the_sea.push(detail_m);
            } else if broad_m >= MOUNTAIN_HEIGHT_M {
                high.push(detail_m);
            }
        }
        let mean = |values: &[f64]| values.iter().sum::<f64>() / values.len() as f64;
        assert!(!by_the_sea.is_empty() && !high.is_empty());
        assert!(
            mean(&high) > 4.0 * mean(&by_the_sea),
            "{} m high, {} m by the sea",
            mean(&high),
            mean(&by_the_sea)
        );
    }
}
