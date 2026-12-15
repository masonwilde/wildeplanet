//! Where a planet's water runs, river or creek: a section of its own, held as curves over the
//! sphere and not on any grid, so the same watercourses serve a ground of any width and say a
//! course finer than the ground's cells.
//!
//! The watercourses are trees of reaches. A reach is a line of points from upstream to
//! downstream with no other joining it between its ends. It ends at the sea or a sink, or
//! where it meets other reaches, and there the reach they all flow into begins, at that very
//! point. Along a reach the bed never rises. Between its points a reach runs on the curve
//! through them ([`crate::curve`]), which a [`ReachCurve`] works out.
//!
//! Where water stands, lake or pond, is a [`WaterBody`]: an outline and the height of its
//! water, which fills the ground inside the outline. A reach may flow into a body and one
//! reach may leave it.
//!
//! The section is read whole ([`PlanetReader::water`]) or by place
//! ([`WaterReader`]): its reaches and bodies lie in pieces deflated apart, and an index over
//! a grid of tiles of the section's own says which run or lie in or beside each tile.

mod body;
mod tiles;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, Write};

use glam::DVec3;

pub use self::body::{WaterBody, innermost_body_containing};

use crate::bytes::{ByteReader, malformed};
use crate::cube::{CubeGrid, Face};
use crate::curve::{mirrored_through, place_between};
use crate::pieces::{DeflatedPiece, PieceLocation, description_len_with_pieces};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};

/// What the water's section is named.
pub const SECTION_NAME: &str = "water";

/// The tiles a face side of the index a writer is given unless it has reason for another.
pub const DEFAULT_INDEX_CELLS_PER_SIDE: u32 = 128;

/// The most tiles a face side an index has, which bounds what a reader holds for it: eight\n/// bytes a tile, 50 MB at this many (worked out).
pub const MAX_INDEX_CELLS_PER_SIDE: u32 = 1024;

/// How many bytes the section's description opens with: how many reaches, how many points,
/// how many bodies, the index's tiles a face side, and how many pieces the reaches lie in
/// and the bodies lie in.
const DESCRIPTION_OPENING_LEN: usize = 6 * size_of::<u32>();

/// The most reaches and bodies together a section holds. A number says a reach where it is
/// under the reach count and a body from there up, and the numbers past this many are kept
/// for what is neither.
const MAX_NUMBERED: u64 = (u32::MAX - 16) as u64;

/// The tiles a face side of the grid outlines are sorted on to find those that may cross.
const CROSSING_GRID_CELLS_PER_SIDE: u32 = 64;

/// The bytes a stored reach takes before its points: how many points, the reach it flows
/// into, and the reach flowing into it that it follows.
const REACH_BYTES: usize = 3 * size_of::<u32>();

/// The bytes a stored point takes: its direction, its bed's height and its flow.
const POINT_BYTES: usize = 5 * size_of::<f32>();

/// What a reach stores for a reach there is not: the one it flows into where it flows into
/// none, and the one it follows where none flows into it.
const NO_REACH: u32 = u32::MAX;

/// The fewest points a reach has: where it starts and where it ends.
const MIN_REACH_POINTS: usize = 2;

/// How many bytes of reaches or of bodies a piece is filled to before the next is begun. A
/// reader after one reach inflates this much.
const PIECE_BYTES: usize = 64 * 1024;

/// What a reach flows into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Downstream {
    /// Nothing: the reach ends at the sea or in a sink.
    #[default]
    Nothing,
    /// The reach standing here in [`Water::reaches`], which begins at this reach's last point.
    Reach(u32),
    /// The body standing here in [`Water::bodies`], inside whose outline this reach ends.
    Body(u32),
}

impl Downstream {
    fn reach(self) -> Option<u32> {
        match self {
            Downstream::Reach(reach) => Some(reach),
            _ => None,
        }
    }

    /// The number a reach stores: a reach's own, a body's after the reaches'.
    pub(crate) fn encode(self, reach_count: u32) -> u32 {
        match self {
            Downstream::Nothing => NO_REACH,
            Downstream::Reach(reach) => reach,
            Downstream::Body(body) => reach_count + body,
        }
    }

    pub(crate) fn decode(number: u32, reach_count: u32) -> Downstream {
        match number {
            NO_REACH => Downstream::Nothing,
            reach if reach < reach_count => Downstream::Reach(reach),
            body => Downstream::Body(body - reach_count),
        }
    }
}

/// One point a reach runs through.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachPoint {
    /// The direction from the planet's centre to the place, of length one.
    pub direction: [f32; 3],
    /// How high the bed lies there, in metres over the sea at nought. It may lie under the
    /// ground the planet's cells say: the water has cut down that far.
    pub bed_elevation_m: f32,
    /// How much water passes, in cubic metres a second, as a mean over the year. A reach's
    /// last point is the first of the reach it flows into, and holds that reach's flow.
    pub flow_m3_per_s: f32,
}

impl ReachPoint {
    fn place(&self) -> DVec3 {
        DVec3::from(self.direction.map(f64::from))
    }
}

/// A stretch of a watercourse that no other joins between its ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Reach {
    /// From upstream to downstream.
    pub points: Vec<ReachPoint>,
    pub downstream: Downstream,
}

impl Reach {
    /// Refuses what can be told of a reach without the others: fewer than two points, a
    /// number that is none, a direction of no length, a flow under nought, two points one
    /// after the other at one place, and a bed that rises downstream.
    fn validate_alone(&self) -> io::Result<()> {
        if self.points.len() < MIN_REACH_POINTS {
            return Err(malformed("a reach of fewer than two points"));
        }
        let is_sound = |point: &ReachPoint| {
            point.direction.iter().all(|part| part.is_finite())
                && point.place().try_normalize().is_some()
                && point.bed_elevation_m.is_finite()
                && point.flow_m3_per_s.is_finite()
                && point.flow_m3_per_s >= 0.0
        };
        if !self.points.iter().all(is_sound) {
            return Err(malformed("a reach point that could not be"));
        }
        let is_one_place = |pair: &[ReachPoint]| pair[0].direction == pair[1].direction;
        if self.points.windows(2).any(is_one_place) {
            return Err(malformed("a reach through one place twice running"));
        }
        let rises = |pair: &[ReachPoint]| pair[1].bed_elevation_m > pair[0].bed_elevation_m;
        if self.points.windows(2).any(rises) {
            return Err(malformed("a watercourse's bed rises downstream"));
        }
        Ok(())
    }

    /// The flow the reach brings to the reach it flows into: its last point but one's, the
    /// last holding the flow of the reach it joins.
    fn own_flow_m3_per_s(&self) -> f32 {
        self.points[self.points.len() - 2].flow_m3_per_s
    }
}

/// A planet's water off the sea: every watercourse and every body of standing water.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Water {
    pub reaches: Vec<Reach>,
    pub bodies: Vec<WaterBody>,
}

impl Water {
    pub fn point_count(&self) -> usize {
        self.reaches.iter().map(|reach| reach.points.len()).sum()
    }

    /// Refuses water that could not be.
    ///
    /// - Of a reach: fewer than two points, a number that is none, a direction of no length,
    ///   a flow under nought, two points one after the other at one place, a bed that rises
    ///   downstream, flowing into a reach or a body there is not, and not ending at the very
    ///   point the reach it flows into begins.
    /// - Of a body: what [`WaterBody`] says of its outline, an outline crossing another's,
    ///   and being left by a reach there is not, by one that leaves another body too, or by
    ///   one a reach flows into.
    /// - Where a reach meets a body, flowing in at its last point or leaving at its first:
    ///   that point outside the body's outline, or its bed over the body's water.
    /// - Water flowing round in a ring, by reaches or through bodies.
    pub fn validate(&self) -> io::Result<()> {
        if self.reaches.len() as u64 + self.bodies.len() as u64 > MAX_NUMBERED {
            return Err(malformed("more reaches and bodies than a file counts"));
        }
        for body in &self.bodies {
            body.validate_alone()?;
        }
        for reach in &self.reaches {
            reach.validate_alone()?;
            let last = reach.points.last().expect("a reach has points");
            match reach.downstream {
                Downstream::Nothing => {}
                Downstream::Reach(downstream) => {
                    let next = self
                        .reaches
                        .get(downstream as usize)
                        .ok_or_else(|| malformed("a reach flows into one there is not"))?;
                    if Some(last) != next.points.first() {
                        return Err(malformed(
                            "a reach does not end where the one it flows into begins",
                        ));
                    }
                }
                Downstream::Body(body) => self
                    .bodies
                    .get(body as usize)
                    .ok_or_else(|| malformed("a reach flows into a body there is not"))?
                    .check_met_at(last)?,
            }
        }
        self.check_outlets()?;
        self.refuse_crossing_outlines()?;
        self.refuse_rings()
    }

    /// Refuses a body left by a reach there is not, by one that leaves another body too, by
    /// one a reach flows into, and by one that does not begin in the body's water.
    fn check_outlets(&self) -> io::Result<()> {
        let mut outlets = HashSet::new();
        for body in &self.bodies {
            let Some(outlet) = body.outlet else {
                continue;
            };
            let reach = self
                .reaches
                .get(outlet as usize)
                .ok_or_else(|| malformed("a body is left by a reach there is not"))?;
            body.check_met_at(&reach.points[0])?;
            if !outlets.insert(outlet) {
                return Err(malformed("a reach leaves two bodies"));
            }
        }
        let flows_into_an_outlet = |reach: &Reach| {
            reach
                .downstream
                .reach()
                .is_some_and(|downstream| outlets.contains(&downstream))
        };
        if self.reaches.iter().any(flows_into_an_outlet) {
            return Err(malformed("a reach flows into the reach that leaves a body"));
        }
        Ok(())
    }

    /// Refuses two bodies whose outlines cross. One wholly inside another is taken.
    ///
    /// Outlines are set against each other only where both run in or beside one tile of a
    /// grid of [`CROSSING_GRID_CELLS_PER_SIDE`], since two that cross do.
    fn refuse_crossing_outlines(&self) -> io::Result<()> {
        let grid = CubeGrid::new(CROSSING_GRID_CELLS_PER_SIDE);
        let mut bodies_by_tile: HashMap<u32, Vec<u32>> = HashMap::new();
        let mut pairs_looked_at = HashSet::new();
        for (number, body) in self.bodies.iter().enumerate() {
            for tile in tiles::outline_tiles(grid, body) {
                let others = bodies_by_tile.entry(tile).or_default();
                for &other in others.iter() {
                    let is_new_pair = pairs_looked_at.insert((other, number as u32));
                    if is_new_pair && body.crosses(&self.bodies[other as usize]) {
                        return Err(malformed("two bodies of water whose outlines cross"));
                    }
                }
                others.push(number as u32);
            }
        }
        Ok(())
    }

    /// The reach a reach's water runs on into, through a body where it flows into one.
    fn reach_after(&self, reach: usize) -> Option<usize> {
        let after = match self.reaches[reach].downstream {
            Downstream::Nothing => None,
            Downstream::Reach(downstream) => Some(downstream),
            Downstream::Body(body) => self.bodies[body as usize].outlet,
        };
        after.map(|reach| reach as usize)
    }

    /// Refuses water that flows round in a ring: every reach followed downstream must end.
    fn refuse_rings(&self) -> io::Result<()> {
        const UNSEEN: u32 = u32::MAX;
        let mut reached_from = vec![UNSEEN; self.reaches.len()];
        for start in 0..self.reaches.len() {
            let mut reach = start;
            while reached_from[reach] == UNSEEN {
                reached_from[reach] = start as u32;
                match self.reach_after(reach) {
                    Some(after) => reach = after,
                    None => break,
                }
                if reached_from[reach] == start as u32 {
                    return Err(malformed("water that flows round in a ring"));
                }
            }
        }
        Ok(())
    }

    /// The body whose water a place has, by its place in [`Water::bodies`]: the body whose
    /// outline the place lies inside, the innermost where one outline lies inside another.
    /// None for a place inside no outline. The place is under that water where its ground
    /// stands under the body's `water_elevation_m`.
    pub fn body_at(&self, direction: DVec3) -> Option<u32> {
        let numbered = self.bodies.iter().enumerate();
        innermost_body_containing(
            numbered.map(|(number, body)| (number as u32, body)),
            direction,
        )
    }

    /// For each reach, the reach flowing into it that brings it the most water, the first
    /// such in the list, none where none flows into it.
    fn greatest_inflows(&self) -> Vec<Option<u32>> {
        let reaches = &self.reaches;
        let mut greatest_inflows: Vec<Option<u32>> = vec![None; reaches.len()];
        for (number, reach) in reaches.iter().enumerate() {
            let Some(downstream) = reach.downstream.reach() else {
                continue;
            };
            let greatest = &mut greatest_inflows[downstream as usize];
            let brings_more = greatest.is_none_or(|other| {
                reach.own_flow_m3_per_s() > reaches[other as usize].own_flow_m3_per_s()
            });
            if brings_more {
                *greatest = Some(number as u32);
            }
        }
        greatest_inflows
    }

    /// The curves the reaches run on. The water must be water [`Water::validate`]
    /// takes.
    pub fn curves(&self) -> ReachCurves<'_> {
        ReachCurves {
            water: self,
            greatest_inflows: self.greatest_inflows(),
        }
    }
}

/// A place on a reach, at or between its points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReachPlace {
    /// The direction from the planet's centre to the place, of length one.
    pub direction: DVec3,
    pub bed_elevation_m: f64,
    pub flow_m3_per_s: f64,
}

/// The curve one reach runs on.
///
/// - Segment `n` runs from the reach's point `n` to the next, on the curve through the points
///   before and after them ([`place_between`]).
/// - The point after the reach's last is the second point of the reach it flows into, and the
///   point before its first is the last but one point of the reach that brings it the most
///   water, the first such by its place in the list. So a channel runs smoothly through a
///   junction. Where there is no such reach the point is the mirrored one, as it is where a
///   reach meets a body of standing water.
/// - The bed's elevation runs straight between a segment's two points by the share along it,
///   so it never rises downstream.
/// - The flow runs straight likewise, but for the last segment of a reach that flows into
///   another: its last point holds the flow of the reach it joins, so the flow there is the
///   segment's first point's all the way.
#[derive(Clone, Debug, PartialEq)]
pub struct ReachCurve<'a> {
    points: Cow<'a, [ReachPoint]>,
    before_first: DVec3,
    after_last: DVec3,
    flows_into_another: bool,
}

impl<'a> ReachCurve<'a> {
    /// The curve of a reach's points, given the last point but one of the reach it follows
    /// and the second point of the reach it flows into, where there are such reaches.
    fn new(
        points: Cow<'a, [ReachPoint]>,
        followed: Option<&ReachPoint>,
        downstream: Option<&ReachPoint>,
    ) -> Self {
        let (first, second) = (points[0].place(), points[1].place());
        let last = points.len() - 1;
        let (last, last_but_one) = (points[last].place(), points[last - 1].place());
        ReachCurve {
            before_first: followed
                .map_or_else(|| mirrored_through(first, second), ReachPoint::place),
            after_last: downstream
                .map_or_else(|| mirrored_through(last, last_but_one), ReachPoint::place),
            flows_into_another: downstream.is_some(),
            points,
        }
    }

    pub fn points(&self) -> &[ReachPoint] {
        &self.points
    }

    /// How many stretches between two points the reach has.
    pub fn segment_count(&self) -> usize {
        self.points.len() - 1
    }

    /// The place a share of the way along a segment, nought at the segment's first point and
    /// one at its second.
    ///
    /// # Panics
    ///
    /// For a segment the reach does not have.
    pub fn place_at(&self, segment: usize, share: f64) -> ReachPlace {
        let points = &self.points;
        let (from, to) = (&points[segment], &points[segment + 1]);
        let before = match segment.checked_sub(1) {
            Some(before) => points[before].place(),
            None => self.before_first,
        };
        let after = points
            .get(segment + 2)
            .map_or(self.after_last, ReachPoint::place);
        let straight = |from: f32, to: f32| f64::from(from) + share * f64::from(to - from);
        let is_last_segment = segment + 2 == points.len();
        ReachPlace {
            direction: place_between(before, from.place(), to.place(), after, share),
            bed_elevation_m: straight(from.bed_elevation_m, to.bed_elevation_m),
            flow_m3_per_s: if is_last_segment && self.flows_into_another {
                f64::from(from.flow_m3_per_s)
            } else {
                straight(from.flow_m3_per_s, to.flow_m3_per_s)
            },
        }
    }
}

/// The curves every reach of a planet runs on.
pub struct ReachCurves<'a> {
    water: &'a Water,
    greatest_inflows: Vec<Option<u32>>,
}

impl<'a> ReachCurves<'a> {
    /// The curve of one reach.
    ///
    /// # Panics
    ///
    /// For a reach there is not.
    pub fn curve(&self, reach: usize) -> ReachCurve<'a> {
        let reaches = &self.water.reaches;
        let followed = self.greatest_inflows[reach].map(|inflow| {
            let points = &reaches[inflow as usize].points;
            &points[points.len() - 2]
        });
        let downstream = reaches[reach]
            .downstream
            .reach()
            .map(|downstream| &reaches[downstream as usize].points[1]);
        ReachCurve::new(Cow::Borrowed(&reaches[reach].points), followed, downstream)
    }

    /// How many stretches between two points a reach has.
    pub fn segment_count(&self, reach: usize) -> usize {
        self.water.reaches[reach].points.len() - 1
    }

    /// The place a share of the way along a reach's segment ([`ReachCurve::place_at`]).
    pub fn place_at(&self, reach: usize, segment: usize, share: f64) -> ReachPlace {
        self.curve(reach).place_at(segment, share)
    }
}

impl WaterBody {
    /// Refuses a reach's point as where the reach meets this body unless it lies inside the
    /// outline with its bed no higher than the water.
    fn check_met_at(&self, point: &ReachPoint) -> io::Result<()> {
        let is_in_the_water =
            self.contains(point.place()) && point.bed_elevation_m <= self.water_elevation_m;
        if !is_in_the_water {
            return Err(malformed(
                "a reach meets a body outside its outline or over its water",
            ));
        }
        Ok(())
    }
}

/// A reach as the section stores it: the reach, and the reach flowing into it that its curve
/// follows.
#[derive(Clone, Debug, PartialEq)]
struct StoredReach {
    reach: Reach,
    greatest_inflow: Option<u32>,
}

/// Appends a reach as the section stores it, one of a water of this many reaches.
fn encode_reach(reach: &Reach, greatest_inflow: Option<u32>, reach_count: u32, into: &mut Vec<u8>) {
    let numbers = [
        reach.points.len() as u32,
        reach.downstream.encode(reach_count),
        greatest_inflow.unwrap_or(NO_REACH),
    ];
    into.reserve(REACH_BYTES + reach.points.len() * POINT_BYTES);
    into.extend(numbers.into_iter().flat_map(u32::to_le_bytes));
    for point in &reach.points {
        let numbers = point
            .direction
            .into_iter()
            .chain([point.bed_elevation_m, point.flow_m3_per_s]);
        into.extend(numbers.flat_map(f32::to_le_bytes));
    }
}

impl StoredReach {
    /// The next reach of a piece's bytes, one of a water of this many reaches, refusing one
    /// that could not be a reach.
    fn decode(rest: &mut ByteReader<'_>, reach_count: u32) -> io::Result<StoredReach> {
        let point_count = rest.u32()? as usize;
        let downstream = Downstream::decode(rest.u32()?, reach_count);
        let greatest_inflow = Some(rest.u32()?).filter(|&reach| reach != NO_REACH);
        if point_count.saturating_mul(POINT_BYTES) > rest.0.len() {
            return Err(malformed("a reach of more points than its piece holds"));
        }
        let mut points = Vec::with_capacity(point_count);
        for _ in 0..point_count {
            points.push(ReachPoint {
                direction: [rest.f32()?, rest.f32()?, rest.f32()?],
                bed_elevation_m: rest.f32()?,
                flow_m3_per_s: rest.f32()?,
            });
        }
        let reach = Reach { points, downstream };
        reach.validate_alone()?;
        Ok(StoredReach {
            reach,
            greatest_inflow,
        })
    }
}

/// Every reach or body of a piece's bytes, which must be this many.
fn decode_piece<T>(
    bytes: &[u8],
    count: usize,
    decode: impl Fn(&mut ByteReader<'_>) -> io::Result<T>,
) -> io::Result<Vec<T>> {
    let mut rest = ByteReader(bytes);
    let mut decoded = Vec::new();
    while !rest.is_empty() {
        decoded.push(decode(&mut rest)?);
    }
    if decoded.len() != count {
        return Err(malformed("a piece that does not hold what it is said to"));
    }
    Ok(decoded)
}

/// How a list of reaches or of bodies is cut into pieces that follow one another.
#[derive(Clone, Debug, PartialEq)]
struct PieceRun {
    /// How many reaches or bodies there are in all.
    count: u32,
    /// The number of the first in each piece, rising from nought.
    first_numbers: Vec<u32>,
}

impl PieceRun {
    /// Cuts this many reaches or bodies into pieces, `encode` appending the one of a number,
    /// a new piece begun once the last holds `piece_bytes`. Gives the pieces' bytes too.
    fn cut(
        count: u32,
        piece_bytes: usize,
        encode: impl Fn(u32, &mut Vec<u8>),
    ) -> (PieceRun, Vec<Vec<u8>>) {
        let mut first_numbers = Vec::new();
        let mut pieces: Vec<Vec<u8>> = Vec::new();
        for number in 0..count {
            if pieces.last().is_none_or(|piece| piece.len() >= piece_bytes) {
                first_numbers.push(number);
                pieces.push(Vec::new());
            }
            encode(number, pieces.last_mut().expect("a piece was begun"));
        }
        let run = PieceRun {
            count,
            first_numbers,
        };
        (run, pieces)
    }

    fn piece_count(&self) -> usize {
        self.first_numbers.len()
    }

    /// A run of this many in this many pieces from a description's first numbers, refusing
    /// first numbers that do not begin at nought and rise within the count, and pieces of
    /// nothing.
    fn decode(rest: &mut ByteReader<'_>, count: u32, piece_count: usize) -> io::Result<PieceRun> {
        if piece_count.saturating_mul(size_of::<u32>()) > rest.0.len() {
            return Err(malformed("water in more pieces than it describes"));
        }
        let first_numbers: Vec<u32> = (0..piece_count)
            .map(|_| rest.u32())
            .collect::<io::Result<_>>()?;
        let rises = first_numbers.windows(2).all(|pair| pair[0] < pair[1]);
        let begins_at_nought = first_numbers.first().is_none_or(|&first| first == 0);
        let ends_within = first_numbers.last().is_none_or(|&last| last < count);
        if !rises || !begins_at_nought || !ends_within || (count > 0) != (piece_count > 0) {
            return Err(malformed("pieces of water that do not follow one another"));
        }
        Ok(PieceRun {
            count,
            first_numbers,
        })
    }

    /// The piece the one of a number lies in and its place among that piece's.
    fn piece_of(&self, number: u32) -> (usize, usize) {
        let piece = self.first_numbers.partition_point(|&first| first <= number) - 1;
        (piece, (number - self.first_numbers[piece]) as usize)
    }

    /// How many a piece holds.
    fn count_in(&self, piece: usize) -> usize {
        let end = self.first_numbers.get(piece + 1).copied();
        (end.unwrap_or(self.count) - self.first_numbers[piece]) as usize
    }
}

/// For each tile of a grid, a list of numbers.
#[derive(Clone, Debug, PartialEq)]
struct TileLists {
    /// For each tile in grid order, where its list begins in `numbers`, and after the last
    /// tile where they all end.
    starts: Vec<u32>,
    /// The lists one after another, each rising.
    numbers: Vec<u32>,
}

impl TileLists {
    /// The lists of a grid of this many tiles from pairs of a tile and a number in its list.
    fn new(tile_count: usize, mut listed: Vec<(u32, u32)>) -> TileLists {
        listed.sort_unstable();
        let mut starts = vec![0u32; tile_count + 1];
        for &(tile, _) in &listed {
            starts[tile as usize + 1] += 1;
        }
        for tile in 0..tile_count {
            starts[tile + 1] += starts[tile];
        }
        TileLists {
            starts,
            numbers: listed.into_iter().map(|(_, number)| number).collect(),
        }
    }

    fn of_tile(&self, tile: usize) -> &[u32] {
        &self.numbers[self.starts[tile] as usize..self.starts[tile + 1] as usize]
    }

    fn encode(&self, into: &mut Vec<u8>) {
        let numbers = self.starts.iter().chain(&self.numbers);
        into.extend(numbers.flat_map(|number| number.to_le_bytes()));
    }

    /// The next lists of an index's bytes, for this many tiles and of numbers under
    /// `number_count`, refusing bytes that are not a start a tile and one more, starts that
    /// do not rise to the count of what follows, and a number that is not under.
    fn decode(
        rest: &mut ByteReader<'_>,
        tile_count: usize,
        number_count: u32,
    ) -> io::Result<TileLists> {
        let not_an_index = || malformed("a water index that is not one");
        let numbers = |count: usize, rest: &mut ByteReader<'_>| {
            if count.saturating_mul(size_of::<u32>()) > rest.0.len() {
                return Err(not_an_index());
            }
            (0..count)
                .map(|_| rest.u32())
                .collect::<io::Result<Vec<u32>>>()
        };
        let starts = numbers(tile_count + 1, rest)?;
        let rises = starts.windows(2).all(|pair| pair[0] <= pair[1]);
        if starts[0] != 0 || !rises {
            return Err(not_an_index());
        }
        let numbers = numbers(starts[tile_count] as usize, rest)?;
        if numbers.iter().any(|&number| number >= number_count) {
            return Err(malformed(
                "a water index naming a reach or a body there is not",
            ));
        }
        Ok(TileLists { starts, numbers })
    }
}

/// The reaches that run in or beside each tile of a grid, and the bodies that lie in each.
#[derive(Clone, Debug, PartialEq)]
struct Index {
    reaches: TileLists,
    bodies: TileLists,
}

impl Index {
    /// The index of this water on a grid. A reach is listed in every tile its curve is found
    /// in and the tiles round those, so in every tile it crosses. A body is listed in every
    /// tile its outline is found in likewise and in every tile inside it.
    fn new(water: &Water, grid: CubeGrid) -> Index {
        let curves = water.curves();
        let mut reaches_listed: Vec<(u32, u32)> = Vec::new();
        let mut tiles_of_reach: Vec<u32> = Vec::new();
        for number in 0..water.reaches.len() {
            let curve = curves.curve(number);
            for segment in 0..curve.segment_count() {
                let points = curve.points();
                let from = points[segment].place().normalize();
                let to = points[segment + 1].place().normalize();
                let steps = tiles::step_count(grid, from, to);
                for step in 0..=steps {
                    let share = f64::from(step) / f64::from(steps);
                    let place = curve.place_at(segment, share).direction;
                    tiles::push_tiles_round(grid, place, &mut tiles_of_reach);
                }
            }
            tiles_of_reach.sort_unstable();
            tiles_of_reach.dedup();
            reaches_listed.extend(tiles_of_reach.drain(..).map(|tile| (tile, number as u32)));
        }
        let bodies_listed = water
            .bodies
            .iter()
            .enumerate()
            .flat_map(|(number, body)| {
                let tiles = tiles::body_tiles(grid, body);
                tiles.into_iter().map(move |tile| (tile, number as u32))
            })
            .collect();
        Index {
            reaches: TileLists::new(grid.sample_count(), reaches_listed),
            bodies: TileLists::new(grid.sample_count(), bodies_listed),
        }
    }

    fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::new();
        self.reaches.encode(&mut bytes);
        self.bodies.encode(&mut bytes);
        bytes
    }

    /// The index of a described section from its piece's bytes, refusing bytes that are not
    /// the reaches' lists and then the bodies' and nothing more.
    fn decode(bytes: &[u8], description: &Description) -> io::Result<Index> {
        let tile_count = description.index_grid.sample_count();
        let mut rest = ByteReader(bytes);
        let reaches = TileLists::decode(&mut rest, tile_count, description.reaches.count)?;
        let bodies = TileLists::decode(&mut rest, tile_count, description.bodies.count)?;
        if !rest.is_empty() {
            return Err(malformed("a water index that is not one"));
        }
        Ok(Index { reaches, bodies })
    }
}

/// What the section's description says before its pieces' lengths.
struct Description {
    point_count: u32,
    index_grid: CubeGrid,
    reaches: PieceRun,
    bodies: PieceRun,
}

impl Description {
    /// How many pieces the section has: its pieces of reaches, its pieces of bodies and its
    /// index.
    fn piece_count(&self) -> usize {
        self.reaches.piece_count() + self.bodies.piece_count() + 1
    }

    fn encoded_len(&self) -> io::Result<usize> {
        let first_numbers_len = (self.piece_count() - 1) * size_of::<u32>();
        description_len_with_pieces(
            self.piece_count(),
            DESCRIPTION_OPENING_LEN + first_numbers_len,
        )
    }

    fn encode(&self) -> Vec<u8> {
        let opening = [
            self.reaches.count,
            self.point_count,
            self.bodies.count,
            self.index_grid.cells_per_side(),
            self.reaches.piece_count() as u32,
            self.bodies.piece_count() as u32,
        ];
        let first_numbers = self
            .reaches
            .first_numbers
            .iter()
            .chain(&self.bodies.first_numbers);
        let numbers = opening.iter().chain(first_numbers);
        numbers.flat_map(|number| number.to_le_bytes()).collect()
    }

    /// The description from a section's, leaving the pieces' lengths unread.
    fn decode(rest: &mut ByteReader<'_>) -> io::Result<Description> {
        let (reach_count, point_count, body_count) = (rest.u32()?, rest.u32()?, rest.u32()?);
        if u64::from(reach_count) + u64::from(body_count) > MAX_NUMBERED {
            return Err(malformed("more reaches and bodies than a file counts"));
        }
        let index_cells_per_side = rest.u32()?;
        if !(1..=MAX_INDEX_CELLS_PER_SIDE).contains(&index_cells_per_side) {
            return Err(malformed("a water index of no tiles or too many"));
        }
        let (reach_pieces, body_pieces) = (rest.u32()? as usize, rest.u32()? as usize);
        Ok(Description {
            point_count,
            index_grid: CubeGrid::new(index_cells_per_side),
            reaches: PieceRun::decode(rest, reach_count, reach_pieces)?,
            bodies: PieceRun::decode(rest, body_count, body_pieces)?,
        })
    }

    /// Where the section's pieces lie, the first at `first_offset`, from the lengths that end
    /// its description.
    fn piece_locations(
        &self,
        lengths: &mut ByteReader<'_>,
        first_offset: u64,
        section_len: u64,
    ) -> io::Result<Vec<PieceLocation>> {
        let is_any_length = |_, _| true;
        let count = self.piece_count();
        PieceLocation::decode_all(lengths, count, first_offset, section_len, is_any_length)
    }
}

fn not_water() -> io::Error {
    malformed("a section named water that is no water")
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's water with an index of the reaches and bodies near each tile of
    /// `index_grid`, refusing water [`Water::validate`] refuses, more points than a file
    /// counts, an index of more than [`MAX_INDEX_CELLS_PER_SIDE`] tiles a face side, and a
    /// second.
    ///
    /// Reaches and bodies are stored in the order given, in pieces of ones that follow one
    /// another. A reader by place inflates the pieces holding those it wants, so ones listed
    /// place by place read fastest.
    pub fn write_water(&mut self, water: &Water, index_grid: CubeGrid) -> io::Result<()> {
        self.write_water_in_pieces_of(water, index_grid, PIECE_BYTES)
    }

    fn write_water_in_pieces_of(
        &mut self,
        water: &Water,
        index_grid: CubeGrid,
        piece_bytes: usize,
    ) -> io::Result<()> {
        water.validate()?;
        let point_count = u32::try_from(water.point_count())
            .map_err(|_| malformed("more reach points than a file counts"))?;
        if index_grid.cells_per_side() > MAX_INDEX_CELLS_PER_SIDE {
            return Err(malformed("a water index of no tiles or too many"));
        }
        let greatest_inflows = water.greatest_inflows();
        let reach_count = water.reaches.len() as u32;
        let (reaches, mut pieces) = PieceRun::cut(reach_count, piece_bytes, |number, into| {
            let number = number as usize;
            let reach = &water.reaches[number];
            encode_reach(reach, greatest_inflows[number], reach_count, into);
        });
        let body_count = water.bodies.len() as u32;
        let (bodies, body_pieces) = PieceRun::cut(body_count, piece_bytes, |number, into| {
            water.bodies[number as usize].encode(into);
        });
        pieces.extend(body_pieces);
        pieces.push(Index::new(water, index_grid).encode());
        let description = Description {
            point_count,
            index_grid,
            reaches,
            bodies,
        };
        self.write_described_pieces(&description, &pieces)
    }

    /// Writes the section of a description and its pieces as they are, unchecked.
    fn write_described_pieces(
        &mut self,
        description: &Description,
        pieces: &[Vec<u8>],
    ) -> io::Result<()> {
        let mut described = description.encode();
        self.begin_section(SECTION_NAME, SectionKind::Water, description.encoded_len()?)?;
        for piece in pieces {
            let deflated = DeflatedPiece::new(piece)?;
            self.write_piece(&deflated.deflated, u64::from(deflated.inflated_len))?;
            deflated.encode_lengths(&mut described);
        }
        self.end_section(described)
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The water the file holds, none where it holds none, refusing a section of that name
    /// that is no water, water that is not what its description counts, water
    /// [`Water::validate`] refuses, and a reach stored as following another than the one
    /// that brings it the most water.
    pub fn water(&mut self) -> io::Result<Option<Water>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Water {
            return Err(not_water());
        }
        let (offset, section_len) = (entry.offset(), entry.deflated_len);
        let described = entry.description().to_vec();
        let mut rest = ByteReader(&described);
        let description = Description::decode(&mut rest)?;
        let locations = description.piece_locations(&mut rest, 0, section_len)?;
        let section = self.read_section_bytes(offset, section_len)?;
        let (reach_run, body_run) = (&description.reaches, &description.bodies);
        let (reach_locations, rest_locations) = locations.split_at(reach_run.piece_count());

        let mut reaches = Vec::with_capacity(reach_run.count as usize);
        let mut followed = Vec::with_capacity(reach_run.count as usize);
        for (piece, location) in reach_locations.iter().enumerate() {
            let bytes = location.inflate(&section)?;
            let decode = |rest: &mut ByteReader<'_>| StoredReach::decode(rest, reach_run.count);
            for stored in decode_piece(&bytes, reach_run.count_in(piece), decode)? {
                reaches.push(stored.reach);
                followed.push(stored.greatest_inflow);
            }
        }
        let mut bodies = Vec::with_capacity(body_run.count as usize);
        for (piece, location) in rest_locations[..body_run.piece_count()].iter().enumerate() {
            let bytes = location.inflate(&section)?;
            bodies.extend(decode_piece(
                &bytes,
                body_run.count_in(piece),
                WaterBody::decode,
            )?);
        }
        let water = Water { reaches, bodies };
        if water.point_count() as u64 != u64::from(description.point_count) {
            return Err(malformed("water that is not what its description counts"));
        }
        water.validate()?;
        if followed != water.greatest_inflows() {
            return Err(malformed(
                "a reach said to follow another than brings it the most water",
            ));
        }
        Ok(Some(water))
    }
}

/// Reads a planet's water by place: the reaches and bodies near a tile, with only the pieces
/// that hold them inflated.
///
/// It holds the section's index: eight bytes a tile, and four for each reach or body listed
/// in one. A reach or a body read alone is checked as far as it can be without the others
/// ([`PlanetReader::water`] checks the whole).
pub struct WaterReader<R> {
    from: R,
    description: Description,
    /// Where the pieces of reaches lie, then the pieces of bodies.
    piece_locations: Vec<PieceLocation>,
    index: Index,
}

impl<R: ReadAt> WaterReader<R> {
    /// Opens a planet's water, reading its index and no reach or body, none for a planet
    /// without a water section.
    pub fn open(from: R) -> io::Result<Option<Self>> {
        let planet = PlanetReader::open(PositionedReader::at_start(&from)?)?;
        let Some(entry) = planet.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Water {
            return Err(not_water());
        }
        let mut rest = ByteReader(entry.description());
        let description = Description::decode(&mut rest)?;
        let mut piece_locations =
            description.piece_locations(&mut rest, entry.offset(), entry.deflated_len)?;
        let index_location = piece_locations.pop().expect("a section has its index");
        let index = Index::decode(&index_location.inflate(&from)?, &description)?;
        Ok(Some(WaterReader {
            from,
            description,
            piece_locations,
            index,
        }))
    }

    pub fn reach_count(&self) -> u32 {
        self.description.reaches.count
    }

    pub fn body_count(&self) -> u32 {
        self.description.bodies.count
    }

    /// The grid of tiles the reaches and bodies are listed by.
    pub fn index_grid(&self) -> CubeGrid {
        self.description.index_grid
    }

    /// The numbers of the reaches that run in a tile of [`Self::index_grid`] or beside it,
    /// rising. Every reach whose curve crosses the tile is among them.
    ///
    /// # Panics
    ///
    /// For a tile off its face.
    pub fn reaches_near(&self, face: Face, row: u32, column: u32) -> &[u32] {
        let tile = self.description.index_grid.sample_index(face, row, column);
        self.index.reaches.of_tile(tile)
    }

    /// The numbers of the bodies that lie in a tile of [`Self::index_grid`] or beside it,
    /// rising. Every body any of whose inside is in the tile is among them.
    ///
    /// # Panics
    ///
    /// For a tile off its face.
    pub fn bodies_near(&self, face: Face, row: u32, column: u32) -> &[u32] {
        let tile = self.description.index_grid.sample_index(face, row, column);
        self.index.bodies.of_tile(tile)
    }

    /// The reach or body of a number in a run whose first piece lies at `first_location`,
    /// inflating its piece unless `pieces` holds it.
    fn stored<'p, T>(
        &self,
        run: &PieceRun,
        first_location: usize,
        pieces: &'p mut HashMap<usize, Vec<T>>,
        number: u32,
        decode: impl Fn(&mut ByteReader<'_>) -> io::Result<T>,
    ) -> io::Result<&'p T> {
        if number >= run.count {
            return Err(malformed("a reach or a body there is not"));
        }
        let (piece, place) = run.piece_of(number);
        if !pieces.contains_key(&piece) {
            let bytes = self.piece_locations[first_location + piece].inflate(&self.from)?;
            pieces.insert(piece, decode_piece(&bytes, run.count_in(piece), decode)?);
        }
        Ok(&pieces[&piece][place])
    }

    fn stored_reach<'p>(
        &self,
        pieces: &'p mut HashMap<usize, Vec<StoredReach>>,
        number: u32,
    ) -> io::Result<&'p StoredReach> {
        let run = &self.description.reaches;
        self.stored(run, 0, pieces, number, |rest| {
            StoredReach::decode(rest, run.count)
        })
    }

    /// The reaches of these numbers, in the order asked, refusing a number past the last.
    pub fn reaches(&self, numbers: &[u32]) -> io::Result<Vec<Reach>> {
        let mut pieces = HashMap::new();
        numbers
            .iter()
            .map(|&number| Ok(self.stored_reach(&mut pieces, number)?.reach.clone()))
            .collect()
    }

    /// The bodies of these numbers, in the order asked, refusing a number past the last.
    pub fn bodies(&self, numbers: &[u32]) -> io::Result<Vec<WaterBody>> {
        let run = &self.description.bodies;
        let first_location = self.description.reaches.piece_count();
        let mut pieces = HashMap::new();
        numbers
            .iter()
            .map(|&number| {
                let body =
                    self.stored(run, first_location, &mut pieces, number, WaterBody::decode)?;
                Ok(body.clone())
            })
            .collect()
    }

    /// The body whose water a place has, as [`Water::body_at`] gives it from the whole, by
    /// its number and with the body.
    pub fn body_at(&self, direction: DVec3) -> io::Result<Option<(u32, WaterBody)>> {
        let (face, row, column) = self.description.index_grid.sample_containing(direction);
        let near = self.bodies_near(face, row, column);
        let mut bodies = self.bodies(near)?;
        let numbered = near.iter().copied().zip(&bodies);
        let Some(number) = innermost_body_containing(numbered, direction) else {
            return Ok(None);
        };
        let place = near.iter().position(|&near| near == number);
        let place = place.expect("the body is one of those near");
        Ok(Some((number, bodies.swap_remove(place))))
    }

    /// The curves of the reaches of these numbers, in the order asked, as
    /// [`Water::curves`] gives them from the whole. Each takes the reach, the reach it
    /// flows into and the reach it follows.
    pub fn curves(&self, numbers: &[u32]) -> io::Result<Vec<ReachCurve<'static>>> {
        let mut pieces = HashMap::new();
        let mut curves = Vec::with_capacity(numbers.len());
        for &number in numbers {
            let stored = self.stored_reach(&mut pieces, number)?.clone();
            let followed = match stored.greatest_inflow {
                Some(inflow) => {
                    let points = &self.stored_reach(&mut pieces, inflow)?.reach.points;
                    Some(points[points.len() - 2])
                }
                None => None,
            };
            let downstream = match stored.reach.downstream.reach() {
                Some(downstream) => {
                    Some(self.stored_reach(&mut pieces, downstream)?.reach.points[1])
                }
                None => None,
            };
            curves.push(ReachCurve::new(
                Cow::Owned(stored.reach.points),
                followed.as_ref(),
                downstream.as_ref(),
            ));
        }
        Ok(curves)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, TAU};
    use std::io::Cursor;

    use super::*;
    use crate::planet::tests::{assert_refused, header};

    fn point(x: f32, bed_elevation_m: f32, flow_m3_per_s: f32) -> ReachPoint {
        ReachPoint {
            direction: [x, 0.0, 1.0],
            bed_elevation_m,
            flow_m3_per_s,
        }
    }

    /// Two streams that meet and run on to the sea as one.
    fn two_streams_and_a_river() -> Water {
        let meeting = point(0.0, 50.0, 7.0);
        let mouth = ReachPoint {
            direction: [0.0, 0.3, 1.0],
            bed_elevation_m: 0.0,
            flow_m3_per_s: 7.0,
        };
        Water {
            reaches: vec![
                Reach {
                    points: vec![point(-0.2, 300.0, 3.0), point(-0.1, 120.0, 3.5), meeting],
                    downstream: Downstream::Reach(2),
                },
                Reach {
                    points: vec![point(0.2, 90.0, 2.0), meeting],
                    downstream: Downstream::Reach(2),
                },
                Reach {
                    points: vec![meeting, mouth],
                    downstream: Downstream::Nothing,
                },
            ],
            bodies: Vec::new(),
        }
    }

    const INDEX_CELLS_PER_SIDE: u32 = 16;

    fn index_grid() -> CubeGrid {
        CubeGrid::new(INDEX_CELLS_PER_SIDE)
    }

    /// A file of this water, each piece of reaches begun once the last holds this
    /// many bytes.
    fn file_in_pieces_of(water: &Water, piece_bytes: usize) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .write_water_in_pieces_of(water, index_grid(), piece_bytes)
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn file_with(water: Option<&Water>) -> Vec<u8> {
        match water {
            Some(water) => file_in_pieces_of(water, PIECE_BYTES),
            None => {
                let writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
                writer.finish().unwrap().into_inner()
            }
        }
    }

    fn read(file: Vec<u8>) -> io::Result<Option<Water>> {
        PlanetReader::open(Cursor::new(file))?.water()
    }

    #[test]
    fn water_read_back_as_written_and_a_file_without_any_has_none() {
        let water = two_streams_and_a_river();
        assert_eq!(read(file_with(Some(&water))).unwrap(), Some(water));
        assert_eq!(
            read(file_with(Some(&Water::default()))).unwrap(),
            Some(Water::default())
        );
        assert_eq!(read(file_with(None)).unwrap(), None);
    }

    fn changed(change: impl FnOnce(&mut Water)) -> Water {
        let mut water = two_streams_and_a_river();
        change(&mut water);
        water
    }

    #[test]
    fn water_that_could_not_be_are_refused_by_the_writer() {
        two_streams_and_a_river().validate().unwrap();
        let not_water = [
            changed(|all| all.reaches[1].points.truncate(1)),
            changed(|all| all.reaches[0].points[0].flow_m3_per_s = -1.0),
            changed(|all| all.reaches[0].points[1].bed_elevation_m = f32::NAN),
            changed(|all| all.reaches[0].points[0].direction = [0.0; 3]),
            changed(|all| all.reaches[0].points[1].bed_elevation_m = 400.0),
            changed(|all| all.reaches[0].points[1].direction = all.reaches[0].points[0].direction),
            changed(|all| all.reaches[1].downstream = Downstream::Reach(3)),
            changed(|all| all.reaches[1].downstream = Downstream::Reach(0)),
            changed(|all| all.reaches[2].downstream = Downstream::Reach(2)),
        ];
        for water in not_water {
            let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
            assert_refused(writer.write_water(&water, index_grid()));
        }
    }

    #[test]
    fn reaches_that_flow_round_in_a_ring_are_refused() {
        let (a, b) = (point(0.0, 10.0, 1.0), point(0.1, 10.0, 1.0));
        let ring = Water {
            reaches: vec![
                Reach {
                    points: vec![a, b],
                    downstream: Downstream::Reach(1),
                },
                Reach {
                    points: vec![b, a],
                    downstream: Downstream::Reach(0),
                },
            ],
            bodies: Vec::new(),
        };
        assert_refused(ring.validate());
    }

    #[test]
    fn a_second_water_and_a_section_of_that_name_and_another_kind_are_refused() {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        let water = two_streams_and_a_river();
        writer.write_water(&water, index_grid()).unwrap();
        assert_refused(writer.write_water(&water, index_grid()));

        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        let file = writer.finish().unwrap().into_inner();
        assert_refused(read(file.clone()));
        assert!(WaterReader::open(file).is_err());
    }

    #[test]
    fn an_index_of_more_tiles_than_a_reader_holds_is_refused() {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        let too_many = CubeGrid::new(MAX_INDEX_CELLS_PER_SIDE + 1);
        assert_refused(writer.write_water(&two_streams_and_a_river(), too_many));
    }

    #[test]
    fn a_piece_of_reaches_cut_short_is_refused() {
        const REACH_COUNT: u32 = 3;
        let stored = StoredReach {
            reach: two_streams_and_a_river().reaches[0].clone(),
            greatest_inflow: None,
        };
        let mut bytes = Vec::new();
        encode_reach(
            &stored.reach,
            stored.greatest_inflow,
            REACH_COUNT,
            &mut bytes,
        );
        let decode = |rest: &mut ByteReader<'_>| StoredReach::decode(rest, REACH_COUNT);
        assert_eq!(decode_piece(&bytes, 1, decode).unwrap(), [stored]);
        assert_refused(decode_piece(&bytes, 2, decode));
        bytes.truncate(bytes.len() - POINT_BYTES);
        assert_refused(decode_piece(&bytes, 1, decode));
    }

    const SHARES: u32 = 16;

    fn shares() -> impl Iterator<Item = f64> {
        (0..=SHARES).map(|step| f64::from(step) / f64::from(SHARES))
    }

    /// A point at an angle round the equator and a height off it.
    fn point_at(
        angle_rad: f32,
        north: f32,
        bed_elevation_m: f32,
        flow_m3_per_s: f32,
    ) -> ReachPoint {
        ReachPoint {
            direction: [angle_rad.cos(), angle_rad.sin(), north],
            bed_elevation_m,
            flow_m3_per_s,
        }
    }

    const MAIN_FLOW_M3_PER_S: f32 = 40.0;
    const SIDE_FLOW_M3_PER_S: f32 = 5.0;
    const JOINED_FLOW_M3_PER_S: f32 = 45.0;

    /// A river running east along the equator, joined from the north by a creek. The creek is
    /// listed first, so that it is not the first inflow by number that the river follows.
    fn a_river_joined_by_a_creek() -> Water {
        let meeting = point_at(0.3, 0.0, 100.0, JOINED_FLOW_M3_PER_S);
        Water {
            reaches: vec![
                Reach {
                    points: vec![
                        point_at(0.3, 0.2, 400.0, SIDE_FLOW_M3_PER_S),
                        point_at(0.3, 0.1, 250.0, SIDE_FLOW_M3_PER_S),
                        meeting,
                    ],
                    downstream: Downstream::Reach(2),
                },
                Reach {
                    points: vec![
                        point_at(0.0, 0.0, 300.0, MAIN_FLOW_M3_PER_S),
                        point_at(0.1, 0.0, 220.0, MAIN_FLOW_M3_PER_S),
                        point_at(0.2, 0.0, 140.0, MAIN_FLOW_M3_PER_S),
                        meeting,
                    ],
                    downstream: Downstream::Reach(2),
                },
                Reach {
                    points: vec![
                        meeting,
                        point_at(0.4, 0.0, 60.0, JOINED_FLOW_M3_PER_S),
                        point_at(0.5, 0.0, 0.0, JOINED_FLOW_M3_PER_S),
                    ],
                    downstream: Downstream::Nothing,
                },
            ],
            bodies: Vec::new(),
        }
    }

    const CREEK: usize = 0;
    const RIVER_ABOVE: usize = 1;
    const RIVER_BELOW: usize = 2;

    #[test]
    fn a_reach_passes_through_its_points_with_their_beds_and_flows() {
        let water = a_river_joined_by_a_creek();
        let curves = water.curves();
        let points = &water.reaches[RIVER_BELOW].points;
        for segment in 0..curves.segment_count(RIVER_BELOW) {
            for (share, point) in [(0.0, points[segment]), (1.0, points[segment + 1])] {
                let place = curves.place_at(RIVER_BELOW, segment, share);
                assert!(place.direction.distance(point.place().normalize()) < 1.0e-12);
                assert_eq!(place.bed_elevation_m, f64::from(point.bed_elevation_m));
                assert_eq!(place.flow_m3_per_s, f64::from(point.flow_m3_per_s));
            }
        }
    }

    #[test]
    fn a_bed_falls_all_the_way_between_two_points_and_is_half_way_down_at_the_half() {
        let water = a_river_joined_by_a_creek();
        let curves = water.curves();
        for reach in 0..water.reaches.len() {
            for segment in 0..curves.segment_count(reach) {
                let beds: Vec<f64> = shares()
                    .map(|share| curves.place_at(reach, segment, share).bed_elevation_m)
                    .collect();
                assert!(beds.windows(2).all(|pair| pair[1] < pair[0]), "{beds:?}");
            }
        }
        let half = curves.place_at(RIVER_ABOVE, 0, 0.5).bed_elevation_m;
        assert_eq!(half, 260.0);
    }

    #[test]
    fn a_reach_carries_its_own_flow_until_the_very_point_it_joins_another() {
        let water = a_river_joined_by_a_creek();
        let curves = water.curves();
        let last = curves.segment_count(CREEK) - 1;
        for share in shares().filter(|&share| share < 1.0) {
            let flow = curves.place_at(CREEK, last, share).flow_m3_per_s;
            assert_eq!(flow, f64::from(SIDE_FLOW_M3_PER_S));
        }
    }

    /// The way a reach runs at a share along a segment, of length one.
    fn heading(curves: &ReachCurves<'_>, reach: usize, segment: usize, share: f64) -> DVec3 {
        const NEAR: f64 = 1.0e-6;
        let (low, high) = ((share - NEAR).max(0.0), (share + NEAR).min(1.0));
        let from = curves.place_at(reach, segment, low).direction;
        (curves.place_at(reach, segment, high).direction - from).normalize()
    }

    #[test]
    fn the_reach_bringing_the_most_water_runs_straight_on_through_a_junction() {
        let water = a_river_joined_by_a_creek();
        let curves = water.curves();
        let leaving = heading(&curves, RIVER_BELOW, 0, 0.0);
        let last_above = curves.segment_count(RIVER_ABOVE) - 1;
        let river_arriving = heading(&curves, RIVER_ABOVE, last_above, 1.0);
        let creek_arriving = heading(&curves, CREEK, curves.segment_count(CREEK) - 1, 1.0);
        assert!(river_arriving.dot(leaving) > 1.0 - 1.0e-6);
        assert!(creek_arriving.dot(leaving) < river_arriving.dot(leaving));
    }

    #[test]
    fn a_creek_turns_towards_the_way_the_river_runs_on_as_it_joins() {
        let water = a_river_joined_by_a_creek();
        let curves = water.curves();
        let last = curves.segment_count(CREEK) - 1;
        let downstream_way = heading(&curves, RIVER_BELOW, 0, 0.0);
        let before_joining = heading(&curves, CREEK, last, 0.0).dot(downstream_way);
        let as_it_joins = heading(&curves, CREEK, last, 1.0).dot(downstream_way);
        assert!(
            as_it_joins > before_joining + 0.1,
            "{before_joining} to {as_it_joins}"
        );
    }

    /// A piece so small that every reach begins a piece of its own.
    const ONE_REACH_A_PIECE: usize = 1;

    #[test]
    fn water_in_many_pieces_read_back_as_written_whole_and_reach_by_reach() {
        let water = a_river_joined_by_a_creek();
        let file = file_in_pieces_of(&water, ONE_REACH_A_PIECE);
        assert_eq!(read(file.clone()).unwrap().as_ref(), Some(&water));
        let reader = WaterReader::open(file).unwrap().unwrap();
        assert_eq!(reader.piece_locations.len(), water.reaches.len());
        assert_eq!(
            reader.reaches(&[2, 0, 1]).unwrap(),
            [2, 0, 1].map(|number: usize| water.reaches[number].clone())
        );
        assert_refused(reader.reaches(&[3]));
    }

    #[test]
    fn a_reader_by_place_gives_each_reach_the_curve_the_whole_gives_it() {
        let water = a_river_joined_by_a_creek();
        let whole = water.curves();
        for piece_bytes in [ONE_REACH_A_PIECE, PIECE_BYTES] {
            let file = file_in_pieces_of(&water, piece_bytes);
            let reader = WaterReader::open(file).unwrap().unwrap();
            let curves = reader.curves(&[0, 1, 2]).unwrap();
            for (number, curve) in curves.iter().enumerate() {
                assert_eq!(*curve, whole.curve(number));
            }
        }
    }

    #[test]
    fn every_reach_is_listed_in_every_tile_its_curve_crosses_and_not_in_every_tile() {
        const PLACES_PER_SEGMENT: u32 = 256;
        let water = a_river_joined_by_a_creek();
        let reader = WaterReader::open(file_with(Some(&water))).unwrap().unwrap();
        let grid = reader.index_grid();
        assert_eq!(grid, index_grid());
        let curves = water.curves();
        for reach in 0..water.reaches.len() {
            for segment in 0..curves.segment_count(reach) {
                for step in 0..=PLACES_PER_SEGMENT {
                    let share = f64::from(step) / f64::from(PLACES_PER_SEGMENT);
                    let place = curves.place_at(reach, segment, share).direction;
                    let (face, row, column) = grid.sample_containing(place);
                    let near = reader.reaches_near(face, row, column);
                    assert!(near.contains(&(reach as u32)), "{reach} at {place}");
                }
            }
        }
        let tiles_with_reaches = (0..grid.sample_count())
            .filter(|&tile| !reader.index.reaches.of_tile(tile).is_empty())
            .count();
        assert!(tiles_with_reaches > 0 && tiles_with_reaches < grid.sample_count() / 4);
        let creeks_head = water.reaches[CREEK].points[0].place();
        let (face, row, column) = grid.sample_containing(creeks_head);
        assert_eq!(reader.reaches_near(face, row, column), [CREEK as u32]);
    }

    #[test]
    fn a_reach_stored_as_following_the_lesser_inflow_is_refused_when_the_whole_is_read() {
        let water = a_river_joined_by_a_creek();
        let mut inflows = water.greatest_inflows();
        assert_eq!(inflows[RIVER_BELOW], Some(RIVER_ABOVE as u32));
        inflows[RIVER_BELOW] = Some(CREEK as u32);
        let reach_count = water.reaches.len() as u32;
        let (reaches, mut pieces) = PieceRun::cut(reach_count, PIECE_BYTES, |number, into| {
            let number = number as usize;
            encode_reach(&water.reaches[number], inflows[number], reach_count, into);
        });
        pieces.push(Index::new(&water, index_grid()).encode());
        let description = Description {
            point_count: water.point_count() as u32,
            index_grid: index_grid(),
            reaches,
            bodies: PieceRun::cut(0, PIECE_BYTES, |_, _| ()).0,
        };
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .write_described_pieces(&description, &pieces)
            .unwrap();
        assert_refused(read(writer.finish().unwrap().into_inner()));
    }

    fn equator(angle_rad: f64) -> DVec3 {
        DVec3::new(angle_rad.cos(), angle_rad.sin(), 0.0)
    }

    /// The places this far from a middle, this many of them, going once round it.
    fn places_round(middle: DVec3, radius_rad: f64, count: u32) -> Vec<DVec3> {
        let middle = middle.normalize();
        let across = middle.any_orthonormal_vector();
        let up = middle.cross(across);
        let place = |number: u32| {
            let turn_rad = TAU * f64::from(number) / f64::from(count);
            let off = across * turn_rad.cos() + up * turn_rad.sin();
            middle * radius_rad.cos() + off * radius_rad.sin()
        };
        (0..count).map(place).collect()
    }

    const LAKE_CORNERS: u32 = 12;

    /// A body with no way out whose outline's corners are this far from its middle.
    fn lake(middle: DVec3, radius_rad: f64, water_elevation_m: f32) -> WaterBody {
        let corners = places_round(middle, radius_rad, LAKE_CORNERS);
        WaterBody {
            outline: corners
                .iter()
                .map(|corner| corner.as_vec3().to_array())
                .collect(),
            water_elevation_m,
            outlet: None,
        }
    }

    const LAKE_ANGLE_RAD: f64 = 0.5;
    const LAKE_RADIUS_RAD: f64 = 0.1;
    const LAKE_ELEVATION_M: f32 = 100.0;
    const STREAM: usize = 0;
    const RIVER_OUT: usize = 1;

    /// A stream running east along the equator into a lake, and a river out of the lake's far
    /// side to the sea. The river's sill stands higher than the bed the stream comes in on.
    fn a_lake_on_a_river() -> Water {
        Water {
            reaches: vec![
                Reach {
                    points: vec![
                        point_at(0.2, 0.0, 300.0, 4.0),
                        point_at(0.3, 0.0, 200.0, 5.0),
                        point_at(0.45, 0.0, 90.0, 6.0),
                    ],
                    downstream: Downstream::Body(0),
                },
                Reach {
                    points: vec![
                        point_at(0.55, 0.0, 95.0, 5.5),
                        point_at(0.7, 0.0, 40.0, 5.5),
                        point_at(0.8, 0.0, 0.0, 5.5),
                    ],
                    downstream: Downstream::Nothing,
                },
            ],
            bodies: vec![WaterBody {
                outlet: Some(RIVER_OUT as u32),
                ..lake(equator(LAKE_ANGLE_RAD), LAKE_RADIUS_RAD, LAKE_ELEVATION_M)
            }],
        }
    }

    #[test]
    fn water_with_a_body_reads_back_as_written_whole_and_body_by_body() {
        let water = a_lake_on_a_river();
        for piece_bytes in [ONE_REACH_A_PIECE, PIECE_BYTES] {
            let file = file_in_pieces_of(&water, piece_bytes);
            assert_eq!(read(file.clone()).unwrap().as_ref(), Some(&water));
            let reader = WaterReader::open(file).unwrap().unwrap();
            assert_eq!(reader.body_count(), 1);
            assert_eq!(reader.bodies(&[0]).unwrap(), water.bodies);
            assert_eq!(reader.reaches(&[1, 0]).unwrap()[1], water.reaches[STREAM]);
            assert_refused(reader.bodies(&[1]));
        }
    }

    #[test]
    fn a_reach_into_a_body_brings_its_flow_to_its_very_last_point() {
        let water = a_lake_on_a_river();
        let curves = water.curves();
        let last = curves.segment_count(STREAM) - 1;
        assert_eq!(curves.place_at(STREAM, last, 0.5).flow_m3_per_s, 5.5);
    }

    fn changed_lake(change: impl FnOnce(&mut Water)) -> Water {
        let mut water = a_lake_on_a_river();
        change(&mut water);
        water
    }

    #[test]
    fn reaches_and_bodies_that_do_not_meet_in_the_water_are_refused() {
        a_lake_on_a_river().validate().unwrap();
        let outside_the_lake = 0.35_f32;
        let above_the_water = 150.0_f32;
        let not_water = [
            changed_lake(|all| all.reaches[STREAM].downstream = Downstream::Body(1)),
            changed_lake(|all| {
                all.reaches[STREAM].points[2] = point_at(outside_the_lake, 0.0, 90.0, 6.0)
            }),
            changed_lake(|all| all.reaches[STREAM].points[2].bed_elevation_m = above_the_water),
            changed_lake(|all| all.bodies[0].outlet = Some(5)),
            changed_lake(|all| all.reaches[RIVER_OUT].points[0] = point_at(0.65, 0.0, 95.0, 5.5)),
            changed_lake(|all| all.reaches[RIVER_OUT].points[0].bed_elevation_m = above_the_water),
        ];
        for water in not_water {
            assert_refused(water.validate());
        }
    }

    #[test]
    fn the_reach_that_leaves_a_body_is_flowed_into_by_no_reach_and_leaves_no_other_body() {
        let joined_at_the_sill = changed_lake(|all| {
            let sill = all.reaches[RIVER_OUT].points[0];
            all.reaches.push(Reach {
                points: vec![point_at(0.5, 0.05, 120.0, 1.0), sill],
                downstream: Downstream::Reach(RIVER_OUT as u32),
            });
        });
        assert_refused(joined_at_the_sill.validate());

        let pond_at_the_sill = |outlet| {
            changed_lake(|all| {
                all.bodies.push(WaterBody {
                    outlet,
                    ..lake(equator(0.56), 0.02, LAKE_ELEVATION_M)
                });
            })
        };
        pond_at_the_sill(None).validate().unwrap();
        assert_refused(pond_at_the_sill(Some(RIVER_OUT as u32)).validate());
    }

    #[test]
    fn water_that_flows_round_in_a_ring_through_a_body_is_refused() {
        let leaving_and_coming_back = |downstream| {
            changed_lake(|all| {
                all.reaches[RIVER_OUT] = Reach {
                    points: vec![
                        point_at(0.55, 0.0, 95.0, 5.5),
                        point_at(0.7, 0.0, 94.0, 5.5),
                        point_at(0.52, 0.02, 93.0, 5.5),
                    ],
                    downstream,
                };
            })
        };
        leaving_and_coming_back(Downstream::Nothing)
            .validate()
            .unwrap();
        assert_refused(leaving_and_coming_back(Downstream::Body(0)).validate());
    }

    fn only(body: WaterBody) -> Water {
        Water {
            reaches: Vec::new(),
            bodies: vec![body],
        }
    }

    #[test]
    fn an_outline_that_could_not_be_is_refused() {
        let pond = || lake(equator(0.0), 0.2, 0.0);
        only(pond()).validate().unwrap();
        let changed = |change: fn(&mut WaterBody)| {
            let mut body = pond();
            change(&mut body);
            only(body)
        };
        let round_the_equator = places_round(DVec3::Z, FRAC_PI_2, 4);
        let not_bodies = [
            changed(|body| body.outline.truncate(2)),
            changed(|body| body.outline[1] = body.outline[0]),
            changed(|body| body.outline[0] = [0.0; 3]),
            changed(|body| body.water_elevation_m = f32::NAN),
            changed(|body| body.outline.swap(1, 2)),
            only(WaterBody {
                outline: round_the_equator
                    .iter()
                    .map(|corner| corner.as_vec3().to_array())
                    .collect(),
                ..pond()
            }),
        ];
        for water in not_bodies {
            assert_refused(water.validate());
        }
    }

    fn two_lakes(second_angle_rad: f64, second_radius_rad: f64) -> Water {
        Water {
            reaches: Vec::new(),
            bodies: vec![
                lake(equator(LAKE_ANGLE_RAD), LAKE_RADIUS_RAD, LAKE_ELEVATION_M),
                lake(
                    equator(second_angle_rad),
                    second_radius_rad,
                    POND_ELEVATION_M,
                ),
            ],
        }
    }

    const POND_ELEVATION_M: f32 = 120.0;
    const POND_RADIUS_RAD: f64 = 0.03;

    #[test]
    fn outlines_that_cross_are_refused_and_one_inside_another_or_apart_is_taken() {
        two_lakes(1.0, LAKE_RADIUS_RAD).validate().unwrap();
        two_lakes(LAKE_ANGLE_RAD, POND_RADIUS_RAD)
            .validate()
            .unwrap();
        assert_refused(two_lakes(0.62, LAKE_RADIUS_RAD).validate());
    }

    #[test]
    fn a_place_has_the_water_of_the_innermost_body_whichever_is_listed_first() {
        let pond_in_a_lake = two_lakes(LAKE_ANGLE_RAD, POND_RADIUS_RAD);
        let mut pond_first = pond_in_a_lake.clone();
        pond_first.bodies.reverse();
        for water in [pond_in_a_lake, pond_first] {
            let reader = WaterReader::open(file_with(Some(&water))).unwrap().unwrap();
            let elevation_at = |angle_rad: f64| {
                let whole = water.body_at(equator(angle_rad));
                let by_place = reader.body_at(equator(angle_rad)).unwrap();
                assert_eq!(by_place.as_ref().map(|(number, _)| *number), whole);
                by_place.map(|(_, body)| body.water_elevation_m)
            };
            assert_eq!(elevation_at(LAKE_ANGLE_RAD), Some(POND_ELEVATION_M));
            assert_eq!(elevation_at(LAKE_ANGLE_RAD + 0.07), Some(LAKE_ELEVATION_M));
            assert_eq!(elevation_at(LAKE_ANGLE_RAD + 0.3), None);
        }
    }

    #[test]
    fn a_body_across_a_cube_edge_and_one_round_a_cube_corner_hold_all_that_lies_inside() {
        const WIDE_RADIUS_RAD: f64 = 0.3;
        const PLACES_ROUND: u32 = 16;
        for middle in [DVec3::new(1.0, 1.0, 0.0), DVec3::ONE] {
            let water = only(lake(middle, WIDE_RADIUS_RAD, LAKE_ELEVATION_M));
            water.validate().unwrap();
            let reader = WaterReader::open(file_with(Some(&water))).unwrap().unwrap();
            let body_at = |place: DVec3| {
                let by_place = reader.body_at(place).unwrap().map(|(number, _)| number);
                assert_eq!(by_place, water.body_at(place));
                by_place
            };
            for inside_rad in [0.0, 0.1, 0.2, 0.28] {
                for place in places_round(middle, inside_rad, PLACES_ROUND) {
                    assert_eq!(body_at(place), Some(0), "{inside_rad} from {middle}");
                }
            }
            for place in places_round(middle, 0.4, PLACES_ROUND) {
                assert_eq!(body_at(place), None);
            }
            assert_eq!(body_at(-middle), None);
            let grid = reader.index_grid();
            let tiles_listing = (0..grid.sample_count())
                .filter(|&tile| !reader.index.bodies.of_tile(tile).is_empty())
                .count();
            assert!(tiles_listing < grid.sample_count() / 4);
        }
    }

    #[test]
    fn a_body_draining_into_a_body_with_no_way_out_is_taken_and_reads_back() {
        let water = changed_lake(|all| {
            all.reaches[RIVER_OUT].downstream = Downstream::Body(1);
            all.bodies.push(lake(equator(0.8), 0.05, 0.0));
        });
        water.validate().unwrap();
        assert_eq!(read(file_with(Some(&water))).unwrap(), Some(water));
    }
}
