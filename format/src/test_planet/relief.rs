//! The test planet's solid ground: layers of noise summed, and how each layer slopes and curves
//! where a direction meets the planet's surface.

use glam::{DMat3, DVec3};

use crate::noise;

/// How far over and under the sea the ground reaches, in metres.
const RELIEF_M: f64 = 5_000.0;

/// How many layers of noise the ground is summed from.
const NOISE_OCTAVES: u32 = 5;

/// How many of the widest layer's lattice points lie across the planet's radius.
const NOISE_BASE_FREQUENCY: f64 = 2.0;

/// How many times as strong each layer of noise is as the one before it.
const NOISE_GAIN: f64 = 0.5;

/// How many steps of a layer's lattice one swing of it up and down again takes, the shortest
/// a lattice carries.
const LATTICE_STEPS_PER_WAVELENGTH: f64 = 2.0;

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

/// How each layer of the ground lies in a direction from the centre of a planet this large, the
/// widest first. Summed, they are how [`solid_elevation_m`] lies before it is rounded.
pub(super) fn layers(direction: DVec3, seed: u32, radius_m: f64) -> impl Iterator<Item = Layer> {
    let along_ground = DMat3::IDENTITY - outer_product(direction, direction);
    noise::fractal_noise_layers(
        direction,
        seed,
        NOISE_OCTAVES,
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
    let whole_strength: f64 = (0..NOISE_OCTAVES)
        .map(|octave| NOISE_GAIN.powi(octave as i32))
        .sum();
    let broad_strength: f64 = (0..layer_count)
        .map(|octave| NOISE_GAIN.powi(octave as i32))
        .sum();
    RELIEF_M * broad_strength / whole_strength
        * noise::fractal_noise(
            direction,
            seed,
            layer_count,
            NOISE_BASE_FREQUENCY,
            NOISE_GAIN,
        )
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
        broad_elevation_m(direction, SEED, NOISE_OCTAVES)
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
        assert_eq!(wavelengths_m.len(), NOISE_OCTAVES as usize);
        assert_eq!(wavelengths_m[0], RADIUS_M);
        assert!(
            wavelengths_m
                .windows(2)
                .all(|pair| pair[1] == pair[0] / 2.0)
        );
    }
}
