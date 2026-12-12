//! Smooth 3D value noise on the integer lattice, for the test planet's ground.
//!
//! The lattice's values come from a hash rather than a table, so the noise is the same
//! everywhere from the numbers themselves and nothing has to ship or agree.

use glam::DVec3;

/// The golden ratio's fraction as a `u64`, the increment SplitMix64 seeds from.
const GOLDEN_RATIO_FRACTION: u64 = 0x9e37_79b9_7f4a_7c15;

/// The two multipliers of SplitMix64's mixing step.
const SPLITMIX_MULTIPLIERS: [u64; 2] = [0xbf58_476d_1ce4_e5b9, 0x94d0_49bb_1331_11eb];

/// The first multiplier of MurmurHash3's 64-bit finishing step.
const MURMUR_MULTIPLIER: u64 = 0xff51_afd7_ed55_8ccd;

/// How much finer each layer of [`fractal_noise`] is than the one before it. Fixed here and
/// not the caller's, since the name octave means a doubling.
const LACUNARITY: f64 = 2.0;

/// Smooth noise in three dimensions, in -1..1: the hashed values at the eight lattice points
/// around a position, blended by a smoothstep along each axis.
pub fn value_noise(position: DVec3, seed: u32) -> f64 {
    let floor = position.floor();
    let fraction = position - floor;
    let DVec3 { x: u, y: v, z: w } = fraction * fraction * (3.0 - 2.0 * fraction);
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

    // The trilinear blend written out as a sum of terms in u, v and w. The test planet's bytes
    // hang on this order of sums, so it is not to be regrouped.
    let (k1, k2, k3) = (b - a, c - a, e - a);
    let (k4, k5, k6) = (a - b - c + d, a - c - e + g, a - b - e + f);
    let k7 = -a + b + c - d + e - f - g + h;
    a + k1 * u + k2 * v + k3 * w + k4 * u * v + k5 * v * w + k6 * w * u + k7 * u * v * w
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
