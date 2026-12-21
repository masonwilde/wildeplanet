//! A curve through points on the sphere, for whatever is drawn finer than the ground's cells:
//! a watercourse, a shore.
//!
//! Between each two points one after the other it is the centripetal Catmull-Rom curve
//! through them, worked on the points as vectors from the planet's centre and put back on the
//! sphere by its length. It passes through every point, takes no handles, and does not turn
//! back on itself between points unevenly spaced. This arithmetic is the meaning of every
//! curve a planet file holds, so everything that reads one draws the same line
//! (`docs/format.md`).

use std::io;

use glam::DVec3;

use crate::bytes::malformed;

/// The power of the distance between two points that the curve's knots are spaced by. A half
/// is the centripetal curve.
const KNOT_SPACING_POWER: f64 = 0.5;

/// The point an open curve is taken to pass through before its end: the end's neighbour
/// mirrored through the end.
pub fn mirrored_through(end: DVec3, neighbour: DVec3) -> DVec3 {
    2.0 * end - neighbour
}

/// The place a share of the way along the curve from `from` to `to`, nought at `from` and one
/// at `to`, on the curve that passes through `before`, `from`, `to` and `after` in that order.
/// A unit vector.
///
/// `from` and `to` must be two places. A `before` at `from`, or an `after` at `to`, is taken
/// as the mirrored point.
pub fn place_between(before: DVec3, from: DVec3, to: DVec3, after: DVec3, share: f64) -> DVec3 {
    let before = if before == from {
        mirrored_through(from, to)
    } else {
        before
    };
    let after = if after == to {
        mirrored_through(to, from)
    } else {
        after
    };
    let next_knot =
        |knot: f64, one: DVec3, other: DVec3| knot + one.distance(other).powf(KNOT_SPACING_POWER);
    let knot_before = 0.0;
    let knot_from = next_knot(knot_before, before, from);
    let knot_to = next_knot(knot_from, from, to);
    let knot_after = next_knot(knot_to, to, after);
    let at = knot_from + share * (knot_to - knot_from);
    let between = |low: f64, high: f64, one: DVec3, other: DVec3| {
        ((high - at) * one + (at - low) * other) / (high - low)
    };
    let first = between(knot_before, knot_from, before, from);
    let second = between(knot_from, knot_to, from, to);
    let third = between(knot_to, knot_after, to, after);
    let early = between(knot_before, knot_to, first, second);
    let late = between(knot_from, knot_after, second, third);
    between(knot_from, knot_to, early, late).normalize()
}

/// A curve through points on the unit sphere, open or closed back onto its first point.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    points: Vec<DVec3>,
    is_closed: bool,
}

/// The fewest points an open curve passes through, and a closed one.
const MIN_OPEN_POINTS: usize = 2;
const MIN_CLOSED_POINTS: usize = 3;

/// How far either side of a share the curve is looked at to find which way it runs there.
const TANGENT_SHARE_STEP: f64 = 1.0e-6;

impl Curve {
    /// The curve through these directions from the planet's centre, in order. Refuses fewer
    /// points than a curve has, a direction of no length, and two points one after the other
    /// at one place, the last and the first of a closed curve among them.
    pub fn new(directions: &[DVec3], is_closed: bool) -> io::Result<Curve> {
        let fewest = if is_closed {
            MIN_CLOSED_POINTS
        } else {
            MIN_OPEN_POINTS
        };
        if directions.len() < fewest {
            return Err(malformed("a curve through too few points"));
        }
        let points: Vec<DVec3> = directions
            .iter()
            .map(|direction| direction.try_normalize())
            .collect::<Option<_>>()
            .ok_or_else(|| malformed("a curve's point with no direction"))?;
        let curve = Curve { points, is_closed };
        let has_a_point_twice = (0..curve.segment_count())
            .any(|segment| curve.point(segment as i64) == curve.point(segment as i64 + 1));
        if has_a_point_twice {
            return Err(malformed("a curve through one place twice running"));
        }
        Ok(curve)
    }

    pub fn points(&self) -> &[DVec3] {
        &self.points
    }

    pub fn is_closed(&self) -> bool {
        self.is_closed
    }

    /// How many stretches between two points the curve has. A closed curve has one from its
    /// last point back to its first.
    pub fn segment_count(&self) -> usize {
        if self.is_closed {
            self.points.len()
        } else {
            self.points.len() - 1
        }
    }

    /// The point this many along from the first, counted round a closed curve and mirrored
    /// past the ends of an open one.
    fn point(&self, number: i64) -> DVec3 {
        let count = self.points.len() as i64;
        if self.is_closed {
            return self.points[number.rem_euclid(count) as usize];
        }
        if number < 0 {
            mirrored_through(self.points[0], self.points[1])
        } else if number >= count {
            let last = self.points.len() - 1;
            mirrored_through(self.points[last], self.points[last - 1])
        } else {
            self.points[number as usize]
        }
    }

    /// The place a share of the way along a segment, nought at the segment's first point and
    /// one at its second. A unit vector.
    ///
    /// # Panics
    ///
    /// For a segment the curve does not have.
    pub fn place_at(&self, segment: usize, share: f64) -> DVec3 {
        assert!(segment < self.segment_count(), "a segment past the curve");
        let from = segment as i64;
        place_between(
            self.point(from - 1),
            self.point(from),
            self.point(from + 1),
            self.point(from + 2),
            share,
        )
    }

    /// The direction square to the curve on its right, seen from outside the sphere, a share
    /// of the way along a segment: of length one and level with the sphere there.
    ///
    /// # Panics
    ///
    /// For a segment the curve does not have.
    pub fn right_at(&self, segment: usize, share: f64) -> DVec3 {
        let before = (share - TANGENT_SHARE_STEP).max(0.0);
        let after = (share + TANGENT_SHARE_STEP).min(1.0);
        let along = self.place_at(segment, after) - self.place_at(segment, before);
        along.cross(self.place_at(segment, share)).normalize()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHARES: u32 = 32;

    fn shares() -> impl Iterator<Item = f64> {
        (0..=SHARES).map(|step| f64::from(step) / f64::from(SHARES))
    }

    /// The direction at an angle round the equator.
    fn on_equator(angle_rad: f64) -> DVec3 {
        DVec3::new(angle_rad.cos(), angle_rad.sin(), 0.0)
    }

    fn angle_round_equator_rad(place: DVec3) -> f64 {
        place.y.atan2(place.x)
    }

    /// Points off any one great circle, unevenly spaced.
    fn winding_points() -> Vec<DVec3> {
        vec![
            DVec3::new(1.0, 0.0, 0.0),
            DVec3::new(1.0, 0.02, 0.01),
            DVec3::new(1.0, 0.03, 0.2),
            DVec3::new(1.0, 0.3, 0.25),
            DVec3::new(1.0, 0.31, 0.1),
        ]
    }

    #[test]
    fn a_curve_running_east_along_the_equator_has_the_south_on_its_right_and_running_west_the_north()
     {
        const STEP_RAD: f64 = 0.1;
        let east: Vec<DVec3> = (0..3)
            .map(|n| on_equator(f64::from(n) * STEP_RAD))
            .collect();
        let west: Vec<DVec3> = east.iter().rev().copied().collect();
        for (points, right) in [(east, DVec3::NEG_Z), (west, DVec3::Z)] {
            let curve = Curve::new(&points, false).unwrap();
            for segment in 0..curve.segment_count() {
                for share in shares() {
                    let right_at = curve.right_at(segment, share);
                    assert!(right_at.distance(right) < 1.0e-6, "{right_at} at {share}");
                    assert!(right_at.dot(curve.place_at(segment, share)).abs() < 1.0e-6);
                }
            }
        }
    }

    #[test]
    fn the_curve_passes_through_every_point_and_stays_on_the_sphere() {
        for is_closed in [false, true] {
            let curve = Curve::new(&winding_points(), is_closed).unwrap();
            let points = curve.points();
            for segment in 0..curve.segment_count() {
                let next = points[(segment + 1) % points.len()];
                assert!(curve.place_at(segment, 0.0).distance(points[segment]) < 1.0e-12);
                assert!(curve.place_at(segment, 1.0).distance(next) < 1.0e-12);
                for share in shares() {
                    let length = curve.place_at(segment, share).length();
                    assert!((length - 1.0).abs() < 1.0e-12);
                }
            }
        }
    }

    #[test]
    fn the_curve_bends_between_points_that_are_not_in_line() {
        let curve = Curve::new(&winding_points(), false).unwrap();
        let points = curve.points();
        let straight = points[1].lerp(points[2], 0.5).normalize();
        assert!(curve.place_at(1, 0.5).distance(straight) > 1.0e-4);
    }

    #[test]
    fn points_on_a_great_circle_give_a_curve_on_it() {
        let points: Vec<DVec3> = [0.0, 0.1, 0.15, 0.6].map(on_equator).to_vec();
        let curve = Curve::new(&points, false).unwrap();
        for segment in 0..curve.segment_count() {
            for share in shares() {
                assert!(curve.place_at(segment, share).z.abs() < 1.0e-12);
            }
        }
    }

    #[test]
    fn the_curve_does_not_turn_back_between_two_near_points_with_far_neighbours() {
        let points: Vec<DVec3> = [0.0, 0.5, 0.501, 1.0].map(on_equator).to_vec();
        let curve = Curve::new(&points, false).unwrap();
        let angles: Vec<f64> = shares()
            .map(|share| angle_round_equator_rad(curve.place_at(1, share)))
            .collect();
        assert!(
            angles.windows(2).all(|pair| pair[0] < pair[1]),
            "{angles:?}"
        );
    }

    #[test]
    fn a_closed_curve_runs_smoothly_through_its_first_point() {
        let curve = Curve::new(&winding_points(), true).unwrap();
        let last = curve.segment_count() - 1;
        const NEAR: f64 = 1.0e-6;
        let arriving = curve.place_at(last, 1.0) - curve.place_at(last, 1.0 - NEAR);
        let leaving = curve.place_at(0, NEAR) - curve.place_at(0, 0.0);
        let turn = arriving.normalize().dot(leaving.normalize());
        assert!(turn > 1.0 - 1.0e-6, "{turn}");
    }

    #[test]
    fn an_open_curve_does_not_run_on_to_its_first_point_and_a_closed_one_does() {
        let open = Curve::new(&winding_points(), false).unwrap();
        let closed = Curve::new(&winding_points(), true).unwrap();
        assert_eq!(open.segment_count() + 1, closed.segment_count());
        let end = closed.place_at(closed.segment_count() - 1, 1.0);
        assert!(end.distance(closed.points()[0]) < 1.0e-12);
    }

    #[test]
    fn too_few_points_a_point_twice_running_and_a_point_with_no_direction_are_refused() {
        let one = DVec3::X;
        let other = DVec3::Y;
        assert!(Curve::new(&[one], false).is_err());
        assert!(Curve::new(&[one, other], true).is_err());
        assert!(Curve::new(&[one, one, other], false).is_err());
        assert!(Curve::new(&[one, other, DVec3::Z, one], true).is_err());
        assert!(Curve::new(&[one, DVec3::ZERO], false).is_err());
        assert!(Curve::new(&[one, other], false).is_ok());
    }
}
