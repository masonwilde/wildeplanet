//! The test planet's summits and passes, found on its ridges. A summit is a crest higher than
//! every other within [`SUMMIT_RADIUS_M`] of it, on its ridge or another, so a ridge's high point
//! and not each bump along it. A pass is where a ridge dips lowest between two summits on it,
//! [`MIN_PASS_DEPTH_M`] or more under the lower. Each stands at its crest's height, the smoothed
//! ground's as the ridge's own.
//!
//! A ridge is broken into lines at its forks, so a pass between summits on two branches of a
//! fork is not found.

use std::collections::HashSet;
use std::f64::consts::FRAC_PI_2;

use glam::DVec3;

use crate::cube::CubeGrid;
use crate::landforms::{LandformLine, LandformPoint, Landforms, RIDGE};
use crate::point_landforms::{PASS, PointLandform, PointLandforms, SUMMIT};
use crate::tile_index::{NARROWEST_TILE_SHARE, push_tiles_round};

/// How far round a summit no crest stands higher, in metres. A guess, to be set by measuring.
const SUMMIT_RADIUS_M: f64 = 5_000.0;

/// How far under the lower of two summits a ridge dips between them for the lowest place
/// between to be a pass, in metres. A guess, to be set by measuring.
const MIN_PASS_DEPTH_M: f32 = 50.0;

/// The section's list of kinds, each at the number below.
const KINDS: [&str; 2] = [SUMMIT, PASS];
const SUMMIT_KIND: u8 = 0;
const PASS_KIND: u8 = 1;

/// A crest point told apart from another at the same place by its direction's bits, as a fork's
/// point is in each line from the fork.
type PlaceKey = [u32; 3];

fn place_key(point: &LandformPoint) -> PlaceKey {
    point.direction.map(f32::to_bits)
}

/// The summits and passes of a planet's ridges, on a planet of this radius.
pub fn point_landforms(landforms: &Landforms, radius_m: u32) -> PointLandforms {
    let ridges: Vec<&LandformLine> = match landforms.kind_number(RIDGE) {
        Some(ridge) => landforms
            .lines
            .iter()
            .filter(|line| line.kind == ridge)
            .collect(),
        None => Vec::new(),
    };
    let summits = summits(&ridges, f64::from(radius_m));
    let summit_keys: HashSet<PlaceKey> = summits.iter().map(|summit| place_key(summit)).collect();
    let mut points: Vec<PointLandform> = summits
        .iter()
        .map(|summit| marked(SUMMIT_KIND, summit))
        .collect();
    let mut pass_keys = HashSet::new();
    for ridge in ridges {
        for pass in passes(ridge, &summit_keys) {
            if pass_keys.insert(place_key(pass)) {
                points.push(marked(PASS_KIND, pass));
            }
        }
    }
    PointLandforms {
        kinds: KINDS.map(str::to_owned).to_vec(),
        points,
    }
}

fn marked(kind: u8, crest: &LandformPoint) -> PointLandform {
    PointLandform {
        kind,
        direction: crest.direction,
        elevation_m: crest.top_elevation_m,
    }
}

/// The ridges' points that stand higher than every other within [`SUMMIT_RADIUS_M`], each
/// once. Of two at one height the first met is the higher.
fn summits<'a>(ridges: &[&'a LandformLine], radius_m: f64) -> Vec<&'a LandformPoint> {
    let mut seen = HashSet::new();
    let crests: Vec<&LandformPoint> = ridges
        .iter()
        .flat_map(|ridge| &ridge.points)
        .filter(|point| seen.insert(place_key(point)))
        .collect();
    let places: Vec<DVec3> = crests.iter().map(|crest| crest.place()).collect();
    let radius_rad = SUMMIT_RADIUS_M / radius_m;
    let tiles = tiles_at_least(radius_rad);
    let mut in_tile: Vec<Vec<usize>> = vec![Vec::new(); tiles.sample_count()];
    for (number, &place) in places.iter().enumerate() {
        let (face, row, column) = tiles.sample_containing(place);
        in_tile[tiles.sample_index(face, row, column)].push(number);
    }
    let stands_over = |one: usize, other: usize| {
        let (one_m, other_m) = (crests[one].top_elevation_m, crests[other].top_elevation_m);
        one_m > other_m || (one_m == other_m && one < other)
    };
    let mut round = Vec::new();
    (0..crests.len())
        .filter(|&number| {
            round.clear();
            push_tiles_round(tiles, places[number], &mut round);
            round.sort_unstable();
            round.dedup();
            round
                .iter()
                .flat_map(|&tile| &in_tile[tile as usize])
                .filter(|&&other| other != number)
                .filter(|&&other| places[number].angle_between(places[other]) <= radius_rad)
                .all(|&other| stands_over(number, other))
        })
        .map(|number| crests[number])
        .collect()
}

/// The coarsest grid whose narrowest tile is at least this wide, so a place's tile and the
/// eight round it hold every place within that angle of it.
fn tiles_at_least(width_rad: f64) -> CubeGrid {
    let cells_per_side = (FRAC_PI_2 * NARROWEST_TILE_SHARE / width_rad).floor();
    CubeGrid::new((cells_per_side as u32).max(1))
}

/// The lowest point between each two summits running along a ridge, where it dips at least
/// [`MIN_PASS_DEPTH_M`] under the lower, the two being last and first round a closed ridge too.
fn passes<'a>(ridge: &'a LandformLine, summit_keys: &HashSet<PlaceKey>) -> Vec<&'a LandformPoint> {
    let points = &ridge.points;
    let on_ridge: Vec<usize> = (0..points.len())
        .filter(|&place| summit_keys.contains(&place_key(&points[place])))
        .collect();
    let mut pairs: Vec<(usize, usize)> = on_ridge.windows(2).map(|pair| (pair[0], pair[1])).collect();
    if ridge.is_closed && on_ridge.len() > 1 {
        pairs.push((on_ridge[on_ridge.len() - 1], on_ridge[0] + points.len()));
    }
    pairs
        .into_iter()
        .filter_map(|(from, to)| {
            let lowest = ((from + 1)..to)
                .map(|place| &points[place % points.len()])
                .min_by(|one, other| one.top_elevation_m.total_cmp(&other.top_elevation_m))?;
            let lower_summit_m = points[from]
                .top_elevation_m
                .min(points[to % points.len()].top_elevation_m);
            (lower_summit_m - lowest.top_elevation_m >= MIN_PASS_DEPTH_M).then_some(lowest)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::landforms::VALLEY_FLOOR;

    /// The default test planet's radius, a face 2^19 m across.
    const RADIUS_M: u32 = 333_772;
    /// How far apart a test ridge's points are, and how many it has.
    const POINT_SPACING_M: f64 = 250.0;
    const POINT_COUNT: usize = 61;
    /// Where along the ridge its two peaks and the saddle between stand, by point: the peaks
    /// 9 km apart, so further than a summit's radius, and the slope up from the saddle to the
    /// higher outside the lower's radius until it is well under the lower.
    const PEAKS: [usize; 2] = [12, 48];
    const SADDLE: usize = 30;
    const HIGHER_PEAK_M: f32 = 1_000.0;
    const LOWER_PEAK_M: f32 = 900.0;
    /// How far under the lower peak the ridge's ends stand.
    const ENDS_UNDER_M: f32 = 300.0;
    /// Saddles under the lower peak by more and less than a pass is.
    const DEEP_SADDLE_UNDER_M: f32 = 2.0 * MIN_PASS_DEPTH_M;
    const SHALLOW_SADDLE_UNDER_M: f32 = MIN_PASS_DEPTH_M / 2.0;
    /// How far north of the test ridge a second one runs: well inside a summit's radius.
    const BESIDE_M: f64 = 1_000.0;

    fn radius_m() -> f64 {
        f64::from(RADIUS_M)
    }

    /// The height at a point of a ridge rising straight from its ends to its peaks and falling
    /// straight to its saddle.
    fn height_m(point: usize, saddle_m: f32) -> f32 {
        let ends_m = LOWER_PEAK_M - ENDS_UNDER_M;
        let knots = [
            (0, ends_m),
            (PEAKS[0], HIGHER_PEAK_M),
            (SADDLE, saddle_m),
            (PEAKS[1], LOWER_PEAK_M),
            (POINT_COUNT - 1, ends_m),
        ];
        let after = knots.iter().position(|&(at, _)| at >= point).unwrap();
        if after == 0 {
            return knots[0].1;
        }
        let ((from, from_m), (to, to_m)) = (knots[after - 1], knots[after]);
        let share = (point - from) as f32 / (to - from) as f32;
        from_m + (to_m - from_m) * share
    }

    /// A ridge running east along a line of latitude, its heights each `height_m` gives less
    /// `under_m`.
    fn ridge(kind: u8, latitude_m: f64, saddle_m: f32, under_m: f32) -> LandformLine {
        let latitude_rad = latitude_m / radius_m();
        let points = (0..POINT_COUNT)
            .map(|point| {
                let longitude_rad = point as f64 * POINT_SPACING_M / radius_m();
                let direction = DVec3::new(
                    longitude_rad.cos() * latitude_rad.cos(),
                    longitude_rad.sin() * latitude_rad.cos(),
                    latitude_rad.sin(),
                );
                let top_m = height_m(point, saddle_m) - under_m;
                LandformPoint {
                    direction: direction.as_vec3().to_array(),
                    top_elevation_m: top_m,
                    foot_elevation_m: top_m - ENDS_UNDER_M,
                }
            })
            .collect();
        LandformLine {
            kind,
            is_closed: false,
            points,
        }
    }

    fn landforms(lines: Vec<LandformLine>) -> Landforms {
        Landforms {
            kinds: vec![RIDGE.to_owned(), VALLEY_FLOOR.to_owned()],
            lines,
        }
    }

    fn of_kind(points: &PointLandforms, kind: u8) -> Vec<PointLandform> {
        points
            .points
            .iter()
            .filter(|point| point.kind == kind)
            .copied()
            .collect()
    }

    #[test]
    fn two_peaks_with_a_deep_saddle_between_are_two_summits_and_a_pass() {
        let line = ridge(0, 0.0, LOWER_PEAK_M - DEEP_SADDLE_UNDER_M, 0.0);
        let found = point_landforms(&landforms(vec![line.clone()]), RADIUS_M);
        found.validate().unwrap();
        let summits = of_kind(&found, SUMMIT_KIND);
        let directions: Vec<[f32; 3]> = summits.iter().map(|summit| summit.direction).collect();
        let peaks = PEAKS.map(|peak| line.points[peak].direction).to_vec();
        assert_eq!(directions, peaks);
        let passes = of_kind(&found, PASS_KIND);
        assert_eq!(passes.len(), 1);
        assert_eq!(passes[0].direction, line.points[SADDLE].direction);
        assert_eq!(passes[0].elevation_m, line.points[SADDLE].top_elevation_m);
    }

    #[test]
    fn a_saddle_shallower_than_a_pass_is_none() {
        let line = ridge(0, 0.0, LOWER_PEAK_M - SHALLOW_SADDLE_UNDER_M, 0.0);
        let found = point_landforms(&landforms(vec![line]), RADIUS_M);
        assert_eq!(of_kind(&found, SUMMIT_KIND).len(), 2);
        assert!(of_kind(&found, PASS_KIND).is_empty());
    }

    #[test]
    fn a_peak_beside_a_higher_ridge_is_no_summit() {
        let saddle_m = LOWER_PEAK_M - DEEP_SADDLE_UNDER_M;
        let higher = ridge(0, 0.0, saddle_m, 0.0);
        let lower = ridge(0, BESIDE_M, saddle_m, 1.0);
        let found = point_landforms(&landforms(vec![lower, higher.clone()]), RADIUS_M);
        let directions: Vec<[f32; 3]> = of_kind(&found, SUMMIT_KIND)
            .iter()
            .map(|summit| summit.direction)
            .collect();
        assert_eq!(directions, PEAKS.map(|peak| higher.points[peak].direction).to_vec());
    }

    #[test]
    fn a_valley_floor_has_no_summits() {
        let floor = ridge(1, 0.0, LOWER_PEAK_M - DEEP_SADDLE_UNDER_M, 0.0);
        assert!(point_landforms(&landforms(vec![floor]), RADIUS_M).points.is_empty());
    }
}
