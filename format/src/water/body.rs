//! A body of standing water: an outline on the sphere and the height its water stands at.
//!
//! The water fills the ground. Inside the outline, ground under the water's elevation is under
//! water, at whatever detail a reader has its ground, and ground over it is dry. So the outline
//! is not the shore: the shore is where the water's elevation meets the ground. Only the
//! outline decides where: a hollow inside it and under the water is wet whether or not the
//! ground joins it to the rest.

use std::io;

use glam::DVec3;

use crate::bytes::{ByteReader, malformed};

/// The fewest points an outline has: a triangle's.
const MIN_OUTLINE_POINTS: usize = 3;

/// The bytes a stored body takes before its outline: how many points, the reach that leaves
/// it, and its water's elevation.
const BODY_BYTES: usize = 2 * size_of::<u32>() + size_of::<f32>();

/// The bytes a stored outline point takes: its direction.
const OUTLINE_POINT_BYTES: usize = 3 * size_of::<f32>();

/// What a body stores for the reach that leaves it where none does.
const NO_REACH: u32 = u32::MAX;

/// The turn round a place, in radians, past which an outline is taken to go round it: half of
/// the whole turn it makes round a place inside it, and it makes none round a place outside.
const HALF_TURN_RAD: f64 = std::f64::consts::PI;

/// How near a side's great circle, in radians, the end of another side is taken to touch it
/// and not to lie to either side. Two sides that share a corner are this near by rounding
/// alone, which is about 1e-16.
const TOUCHING_RAD: f64 = 1.0e-12;

/// A body of standing water: a lake, a pond, a tarn.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterBody {
    /// The corners of the outline in order, each the direction from the planet's centre to
    /// the place. The sides between them, and from the last to the first, are great-circle
    /// arcs. The outline fits in half the sphere, and its inside is the side that does.
    pub outline: Vec<[f32; 3]>,
    /// How high the water stands, in metres over the sea at nought.
    pub water_elevation_m: f32,
    /// Where in the water's reaches the reach that leaves the body stands, none for a body
    /// nothing flows out of. That reach's first point is the sill.
    pub outlet: Option<u32>,
}

/// The place a share of the way along the great-circle arc from one place to another, both of
/// length one and not opposite.
pub(super) fn arc_place(from: DVec3, to: DVec3, share: f64) -> DVec3 {
    let angle_rad = from.cross(to).length().atan2(from.dot(to));
    let weight = |share: f64| (share * angle_rad).sin();
    (from * weight(1.0 - share) + to * weight(share))
        .try_normalize()
        .unwrap_or(from)
}

/// Whether the arc from `a` to `b` and the arc from `c` to `d` cross, each shorter than half
/// a turn. Arcs that only touch, at an end or along a stretch, do not cross.
fn arcs_cross([a, b]: [DVec3; 2], [c, d]: [DVec3; 2]) -> bool {
    let (first_plane, second_plane) = (a.cross(b).normalize(), c.cross(d).normalize());
    let straddles = |plane: DVec3, from: DVec3, to: DVec3| {
        let (from_off, to_off) = (plane.dot(from), plane.dot(to));
        from_off * to_off < 0.0 && from_off.abs() > TOUCHING_RAD && to_off.abs() > TOUCHING_RAD
    };
    let second_straddles_first = straddles(first_plane, c, d);
    let first_straddles_second = straddles(second_plane, a, b);
    let where_circles_meet = first_plane.cross(second_plane);
    let on_one_side_of_the_sphere = where_circles_meet.dot(a + b) * where_circles_meet.dot(c + d);
    second_straddles_first && first_straddles_second && on_one_side_of_the_sphere > 0.0
}

impl WaterBody {
    /// The outline's corners as places of length one. The body must be one
    /// [`Self::validate_alone`] takes.
    pub(super) fn corners(&self) -> impl ExactSizeIterator<Item = DVec3> + Clone + '_ {
        self.outline
            .iter()
            .map(|corner| DVec3::from(corner.map(f64::from)).normalize())
    }

    /// The outline's sides, the last from its last corner back to its first.
    pub(super) fn sides(&self) -> impl Iterator<Item = [DVec3; 2]> + Clone + '_ {
        let next = self.corners().cycle().skip(1);
        self.corners().zip(next).map(|(from, to)| [from, to])
    }

    /// The middle of the half of the sphere the outline fits in, none where its corners
    /// balance about the planet's centre.
    fn middle(&self) -> Option<DVec3> {
        self.corners().sum::<DVec3>().try_normalize()
    }

    /// Refuses what can be told of a body without the reaches: fewer than three corners, a
    /// number that is none, a direction of no length, two corners one after the other at one
    /// place, an outline that does not fit in half the sphere, and one that crosses itself.
    ///
    /// Looking for a crossing sets every side against every other.
    pub(super) fn validate_alone(&self) -> io::Result<()> {
        if self.outline.len() < MIN_OUTLINE_POINTS {
            return Err(malformed("an outline of fewer than three corners"));
        }
        let is_sound = |corner: &[f32; 3]| {
            corner.iter().all(|part| part.is_finite())
                && DVec3::from(corner.map(f64::from)).try_normalize().is_some()
        };
        if !self.outline.iter().all(is_sound) || !self.water_elevation_m.is_finite() {
            return Err(malformed("a body of water that could not be"));
        }
        let next = self.outline.iter().cycle().skip(1);
        if self.outline.iter().zip(next).any(|(from, to)| from == to) {
            return Err(malformed("an outline through one place twice running"));
        }
        let fits_in_half = self
            .middle()
            .is_some_and(|middle| self.corners().all(|corner| corner.dot(middle) > 0.0));
        if !fits_in_half {
            return Err(malformed("an outline wider than half the sphere"));
        }
        let sides: Vec<[DVec3; 2]> = self.sides().collect();
        let crosses_itself = sides
            .iter()
            .enumerate()
            .any(|(number, &side)| sides[..number].iter().any(|&other| arcs_cross(side, other)));
        if crosses_itself {
            return Err(malformed("an outline that crosses itself"));
        }
        Ok(())
    }

    /// Whether a place lies inside the outline. The body must be one a water section takes.
    pub fn contains(&self, direction: DVec3) -> bool {
        let Some(place) = direction.try_normalize() else {
            return false;
        };
        if self.middle().is_none_or(|middle| place.dot(middle) <= 0.0) {
            return false;
        }
        let turn_rad: f64 = self
            .sides()
            .map(|[from, to]| {
                let across = place.dot(from.cross(to));
                let along = from.dot(to) - from.dot(place) * to.dot(place);
                across.atan2(along)
            })
            .sum();
        turn_rad.abs() > HALF_TURN_RAD
    }

    /// Whether this body's outline crosses another's.
    pub(super) fn crosses(&self, other: &WaterBody) -> bool {
        self.sides()
            .any(|side| other.sides().any(|other_side| arcs_cross(side, other_side)))
    }

    pub(super) fn encode(&self, into: &mut Vec<u8>) {
        into.reserve(BODY_BYTES + self.outline.len() * OUTLINE_POINT_BYTES);
        into.extend_from_slice(&(self.outline.len() as u32).to_le_bytes());
        into.extend_from_slice(&self.outlet.unwrap_or(NO_REACH).to_le_bytes());
        into.extend_from_slice(&self.water_elevation_m.to_le_bytes());
        into.extend(
            self.outline
                .iter()
                .flatten()
                .flat_map(|part| part.to_le_bytes()),
        );
    }

    /// The next body of a piece's bytes, refusing one that could not be a body.
    pub(super) fn decode(rest: &mut ByteReader<'_>) -> io::Result<WaterBody> {
        let corner_count = rest.u32()? as usize;
        let outlet = Some(rest.u32()?).filter(|&reach| reach != NO_REACH);
        let water_elevation_m = rest.f32()?;
        if corner_count.saturating_mul(OUTLINE_POINT_BYTES) > rest.0.len() {
            return Err(malformed("an outline of more corners than its piece holds"));
        }
        let outline = (0..corner_count)
            .map(|_| Ok([rest.f32()?, rest.f32()?, rest.f32()?]))
            .collect::<io::Result<_>>()?;
        let body = WaterBody {
            outline,
            water_elevation_m,
            outlet,
        };
        body.validate_alone()?;
        Ok(body)
    }
}

/// Of some bodies, each with its number, the one whose water a place has: the body the place
/// lies inside, and where it lies inside several, one inside another, the innermost. None
/// where it lies inside none. The bodies must be ones a water section takes, whose outlines
/// do not cross.
pub fn innermost_body_containing<'a>(
    bodies: impl IntoIterator<Item = (u32, &'a WaterBody)>,
    direction: DVec3,
) -> Option<u32> {
    let containing: Vec<(u32, &WaterBody)> = bodies
        .into_iter()
        .filter(|(_, body)| body.contains(direction))
        .collect();
    let bodies_round = |number: u32, body: &WaterBody| {
        let corner = body.corners().next().expect("an outline has corners");
        containing
            .iter()
            .filter(|&&(other_number, other)| other_number != number && other.contains(corner))
            .count()
    };
    containing
        .iter()
        .max_by_key(|&&(number, body)| (bodies_round(number, body), std::cmp::Reverse(number)))
        .map(|&(number, _)| number)
}
