//! Smooth 3D value noise on the integer lattice, for the test planet's ground.
//!
//! The lattice's values come from a hash rather than a table, so the noise is the same
//! everywhere from the numbers themselves and nothing has to ship or agree.

use glam::{DMat3, DVec3};

/// The golden ratio's fraction as a `u64`, the increment SplitMix64 seeds from.
const GOLDEN_RATIO_FRACTION: u64 = 0x9e37_79b9_7f4a_7c15;

/// The two multipliers of SplitMix64's mixing step.
const SPLITMIX_MULTIPLIERS: [u64; 2] = [0xbf58_476d_1ce4_e5b9, 0x94d0_49bb_1331_11eb];

/// The first multiplier of MurmurHash3's 64-bit finishing step.
const MURMUR_MULTIPLIER: u64 = 0xff51_afd7_ed55_8ccd;

/// How much finer each layer of [`fractal_noise`] is than the one before it. Fixed here and
/// not the caller's, since the name octave means a doubling.
pub(crate) const LACUNARITY: f64 = 2.0;

/// Smooth noise in three dimensions, in -1..1: the hashed values at the eight lattice points
/// around a position, blended by a smoothstep along each axis.
pub fn value_noise(position: DVec3, seed: u32) -> f64 {
    let Blend {
        fraction,
        a,
        k: [k1, k2, k3, k4, k5, k6, k7],
    } = Blend::at(position, seed);
    let DVec3 { x: u, y: v, z: w } = fraction * fraction * (3.0 - 2.0 * fraction);
    // The test planet's bytes hang on this order of sums, so it is not to be regrouped.
    a + k1 * u + k2 * v + k3 * w + k4 * u * v + k5 * v * w + k6 * w * u + k7 * u * v * w
}

/// The trilinear blend of the eight lattice values around a position, written out as a sum of
/// terms in the smoothed fractions `u`, `v` and `w`:
/// `a + k1 u + k2 v + k3 w + k4 uv + k5 vw + k6 wu + k7 uvw`.
struct Blend {
    /// How far the position lies past the lattice point under it along each axis, in 0..1.
    fraction: DVec3,
    a: f64,
    k: [f64; 7],
}

impl Blend {
    fn at(position: DVec3, seed: u32) -> Blend {
        let floor = position.floor();
        let corner = |dx: i64, dy: i64, dz: i64| {
            lattice_value(
                floor.x as i64 + dx,
                floor.y as i64 + dy,
                floor.z as i64 + dz,
                seed,
            )
        };
        let (a, b, c, d) = (
            corner(0, 0, 0),
            corner(1, 0, 0),
            corner(0, 1, 0),
            corner(1, 1, 0),
        );
        let (e, f, g, h) = (
            corner(0, 0, 1),
            corner(1, 0, 1),
            corner(0, 1, 1),
            corner(1, 1, 1),
        );
        let (k1, k2, k3) = (b - a, c - a, e - a);
        let (k4, k5, k6) = (a - b - c + d, a - c - e + g, a - b - e + f);
        let k7 = -a + b + c - d + e - f - g + h;
        Blend {
            fraction: position - floor,
            a,
            k: [k1, k2, k3, k4, k5, k6, k7],
        }
    }
}

/// How a function of position changes about one position: its gradient and its matrix of
/// second derivatives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Derivatives {
    pub gradient: DVec3,
    pub hessian: DMat3,
}

/// How [`value_noise`] changes about a position. The gradient has no jump anywhere. The second
/// derivatives jump across a lattice plane, where one smoothstep ends and the next begins.
pub fn value_noise_derivatives(position: DVec3, seed: u32) -> Derivatives {
    let Blend {
        fraction,
        k: [k1, k2, k3, k4, k5, k6, k7],
        ..
    } = Blend::at(position, seed);
    let DVec3 { x: u, y: v, z: w } = fraction * fraction * (3.0 - 2.0 * fraction);
    let smoothstep_slope = 6.0 * fraction * (1.0 - fraction);
    let smoothstep_bend = 6.0 - 12.0 * fraction;
    let by_smoothed = DVec3::new(
        k1 + k4 * v + k6 * w + k7 * v * w,
        k2 + k4 * u + k5 * w + k7 * u * w,
        k3 + k5 * v + k6 * u + k7 * u * v,
    );
    let xy = (k4 + k7 * w) * smoothstep_slope.x * smoothstep_slope.y;
    let yz = (k5 + k7 * u) * smoothstep_slope.y * smoothstep_slope.z;
    let zx = (k6 + k7 * v) * smoothstep_slope.z * smoothstep_slope.x;
    let along_axes = by_smoothed * smoothstep_bend;
    Derivatives {
        gradient: by_smoothed * smoothstep_slope,
        hessian: DMat3::from_cols(
            DVec3::new(along_axes.x, xy, zx),
            DVec3::new(xy, along_axes.y, yz),
            DVec3::new(zx, yz, along_axes.z),
        ),
    }
}

/// One of the layers [`fractal_noise`] sums, as its share of the sum.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FractalLayer {
    /// How many of the layer's lattice points lie along a unit of position.
    pub frequency: f64,
    /// How the layer's share of [`fractal_noise`] changes about the position.
    pub derivatives: Derivatives,
}

/// How each layer of [`fractal_noise`] changes about a position, the widest first. Summed, they
/// are how the whole changes.
pub fn fractal_noise_layers(
    position: DVec3,
    seed: u32,
    octaves: u32,
    base_frequency: f64,
    gain: f64,
) -> impl Iterator<Item = FractalLayer> {
    let amplitudes: f64 = (0..octaves).map(|octave| gain.powi(octave as i32)).sum();
    (0..octaves).map(move |octave| {
        let frequency = base_frequency * LACUNARITY.powi(octave as i32);
        let share = gain.powi(octave as i32) / amplitudes;
        let Derivatives { gradient, hessian } =
            value_noise_derivatives(position * frequency, seed.wrapping_add(octave));
        FractalLayer {
            frequency,
            derivatives: Derivatives {
                gradient: gradient * (share * frequency),
                hessian: hessian * (share * frequency * frequency),
            },
        }
    })
}

/// Layers of [`value_noise`] summed, in -1..1: the first at `base_frequency` lattice points to
/// a unit of position, each after it [`LACUNARITY`] times as fine, `gain` times as strong and
/// from the next seed, the sum divided by the layers' strengths together.
pub fn fractal_noise(
    position: DVec3,
    seed: u32,
    octaves: u32,
    base_frequency: f64,
    gain: f64,
) -> f64 {
    let (mut sum, mut amplitude, mut amplitudes, mut frequency) = (0.0, 1.0, 0.0, base_frequency);
    for octave in 0..octaves {
        sum += amplitude * value_noise(position * frequency, seed.wrapping_add(octave));
        amplitudes += amplitude;
        amplitude *= gain;
        frequency *= LACUNARITY;
    }
    sum / amplitudes
}

/// The value at a lattice point, in -1..1: a mix of this module's own, which borrows the
/// multipliers of two published hashes and is neither of them. Its shifts are chosen, and all
/// that is asked of it is that neighbouring points get unlike values.
fn lattice_value(x: i64, y: i64, z: i64, seed: u32) -> f64 {
    let mut hash = u64::from(seed) ^ GOLDEN_RATIO_FRACTION;
    for coordinate in [x as u64, y as u64, z as u64] {
        hash ^= coordinate.wrapping_mul(SPLITMIX_MULTIPLIERS[0]);
        hash = hash.wrapping_mul(SPLITMIX_MULTIPLIERS[1]);
        hash ^= hash >> 31;
    }
    hash ^= hash >> 33;
    hash = hash.wrapping_mul(MURMUR_MULTIPLIER);
    hash ^= hash >> 29;
    let mantissa = hash >> (u64::BITS - f64::MANTISSA_DIGITS);
    (mantissa as f64 / (1u64 << f64::MANTISSA_DIGITS) as f64) * 2.0 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn positions() -> impl Iterator<Item = DVec3> {
        (0..200).map(|n| {
            let t = f64::from(n) * 0.137;
            DVec3::new(t * 3.1, (t * 1.7).sin() * 4.0, t.cos() * 2.3)
        })
    }

    #[test]
    fn noise_stays_within_one_of_nought_and_is_not_all_one_value() {
        let values: Vec<f64> = positions()
            .map(|position| fractal_noise(position, 5, 4, 2.0, 0.5))
            .collect();
        assert!(values.iter().all(|value| (-1.0..=1.0).contains(value)));
        assert!(values.iter().any(|&value| value > 0.0) && values.iter().any(|&value| value < 0.0));
    }

    #[test]
    fn a_seed_gives_the_same_noise_again_and_another_seed_other_noise() {
        assert!(positions().all(|position| value_noise(position, 5) == value_noise(position, 5)));
        assert!(positions().any(|position| value_noise(position, 5) != value_noise(position, 6)));
    }

    /// A step short enough that the noise's fourth derivative adds little to a difference
    /// across it, and long enough that rounding does not swamp a second difference.
    const DIFFERENCE_STEP: f64 = 1e-4;

    fn fractal(position: DVec3) -> f64 {
        fractal_noise(position, 5, 4, 2.0, 0.5)
    }

    fn fractal_derivatives(position: DVec3) -> Derivatives {
        fractal_noise_layers(position, 5, 4, 2.0, 0.5)
            .map(|layer| layer.derivatives)
            .reduce(|sum, layer| Derivatives {
                gradient: sum.gradient + layer.gradient,
                hessian: sum.hessian + layer.hessian,
            })
            .unwrap()
    }

    /// Positions none of whose differences below cross a lattice plane of the finest layer,
    /// where the second derivatives jump.
    fn positions_inside_lattice_cells() -> impl Iterator<Item = DVec3> {
        let finest_frequency = 16.0;
        positions().map(move |position| {
            ((position * finest_frequency).floor() + DVec3::new(0.3, 0.5, 0.7)) / finest_frequency
        })
    }

    #[test]
    fn the_layers_gradients_summed_are_how_the_noise_changes_over_a_short_step() {
        for position in positions_inside_lattice_cells() {
            let gradient = fractal_derivatives(position).gradient;
            for axis in DVec3::AXES {
                let step = axis * DIFFERENCE_STEP;
                let difference =
                    (fractal(position + step) - fractal(position - step)) / (2.0 * DIFFERENCE_STEP);
                assert!(
                    (gradient.dot(axis) - difference).abs() < 1e-5 * (1.0 + difference.abs()),
                    "{} against {difference} at {position}",
                    gradient.dot(axis)
                );
            }
        }
    }

    #[test]
    fn the_layers_second_derivatives_summed_are_how_the_gradient_changes_over_a_short_step() {
        for position in positions_inside_lattice_cells() {
            let hessian = fractal_derivatives(position).hessian;
            for axis in DVec3::AXES {
                let step = axis * DIFFERENCE_STEP;
                let difference = (fractal_derivatives(position + step).gradient
                    - fractal_derivatives(position - step).gradient)
                    / (2.0 * DIFFERENCE_STEP);
                let column = hessian * axis;
                assert!(
                    (column - difference).length() < 1e-4 * (1.0 + difference.length()),
                    "{column} against {difference} at {position}"
                );
            }
        }
    }

    #[test]
    fn noise_does_not_jump_across_a_lattice_plane() {
        let step = 1e-9;
        for position in positions() {
            let on_plane = DVec3::new(position.x.floor(), position.y, position.z);
            let jump = value_noise(on_plane, 5) - value_noise(on_plane - DVec3::X * step, 5);
            assert!(jump.abs() < 1e-6, "a jump of {jump} at {on_plane}");
        }
    }
}
