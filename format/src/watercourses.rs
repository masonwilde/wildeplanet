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
//! The section is read whole ([`PlanetReader::watercourses`]) or by place
//! ([`WatercoursesReader`]): its reaches lie in pieces deflated apart, and an index over a grid
//! of tiles of the section's own says which reaches run in or beside each tile.

use std::borrow::Cow;
use std::collections::HashMap;
use std::f64::consts::FRAC_PI_2;
use std::io::{self, Read, Seek, Write};

use glam::DVec3;

use crate::bytes::{ByteReader, malformed};
use crate::cube::{CubeGrid, Face};
use crate::curve::{mirrored_through, place_between};
use crate::pieces::{DeflatedPiece, PieceLocation, description_len_with_pieces};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};

/// What the watercourses' section is named.
pub const SECTION_NAME: &str = "watercourses";

/// The tiles a face side of the index a writer is given unless it has reason for another.
pub const DEFAULT_INDEX_CELLS_PER_SIDE: u32 = 128;

/// The most tiles a face side an index has, which bounds what a reader holds for it: four
/// bytes a tile, 25 MiB at this many.
pub const MAX_INDEX_CELLS_PER_SIDE: u32 = 1024;

/// How many bytes the section's description opens with: how many reaches, how many points,
/// the index's tiles a face side, and how many pieces the reaches lie in.
const DESCRIPTION_OPENING_LEN: usize = 4 * size_of::<u32>();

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

/// How many bytes of reaches a piece is filled to before the next is begun. A reader after
/// one reach inflates this much.
const PIECE_BYTES: usize = 64 * 1024;

/// How much narrower than the widest the narrowest tile of a grid is, at the least
/// (`CubeGrid`: 0.71 beside the middle of a face's edge).
const NARROWEST_TILE_SHARE: f64 = 0.7;

/// How many places a tile's width a reach's curve is looked at to find the tiles it runs in.
const PLACES_PER_TILE_WIDTH: f64 = 2.0;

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
    /// Where in [`Watercourses::reaches`] the reach this one flows into stands, none for one
    /// that ends at the sea or in a sink.
    pub downstream: Option<u32>,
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

/// Every watercourse of a planet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Watercourses {
    pub reaches: Vec<Reach>,
}

impl Watercourses {
    pub fn point_count(&self) -> usize {
        self.reaches.iter().map(|reach| reach.points.len()).sum()
    }

    /// Refuses a reach of fewer than two points, a number that is none, a direction of no
    /// length, a flow under nought, two points of a reach one after the other at one place, a
    /// bed that rises downstream, a reach flowing into itself, into a reach there is not or
    /// round in a ring, and one that does not end at the very point the next begins.
    pub fn validate(&self) -> io::Result<()> {
        u32::try_from(self.reaches.len())
            .ok()
            .filter(|&count| count < NO_REACH)
            .ok_or_else(|| malformed("more reaches than a file counts"))?;
        for reach in &self.reaches {
            reach.validate_alone()?;
            if let Some(downstream) = reach.downstream {
                let next = self
                    .reaches
                    .get(downstream as usize)
                    .ok_or_else(|| malformed("a reach flows into one there is not"))?;
                if reach.points.last() != next.points.first() {
                    return Err(malformed(
                        "a reach does not end where the one it flows into begins",
                    ));
                }
            }
        }
        self.refuse_rings()
    }

    /// Refuses reaches that flow round in a ring: every reach followed downstream must end.
    fn refuse_rings(&self) -> io::Result<()> {
        const UNSEEN: u32 = u32::MAX;
        let mut reached_from = vec![UNSEEN; self.reaches.len()];
        for start in 0..self.reaches.len() {
            let mut reach = start;
            while reached_from[reach] == UNSEEN {
                reached_from[reach] = start as u32;
                match self.reaches[reach].downstream {
                    Some(downstream) => reach = downstream as usize,
                    None => break,
                }
                if reached_from[reach] == start as u32 {
                    return Err(malformed("reaches that flow round in a ring"));
                }
            }
        }
        Ok(())
    }

    /// For each reach, the reach flowing into it that brings it the most water, the first
    /// such in the list, none where none flows into it.
    fn greatest_inflows(&self) -> Vec<Option<u32>> {
        let reaches = &self.reaches;
        let mut greatest_inflows: Vec<Option<u32>> = vec![None; reaches.len()];
        for (number, reach) in reaches.iter().enumerate() {
            let Some(downstream) = reach.downstream else {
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

    /// The curves the reaches run on. The watercourses must be ones [`Watercourses::validate`]
    /// takes.
    pub fn curves(&self) -> ReachCurves<'_> {
        ReachCurves {
            watercourses: self,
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
///   junction. Where there is no such reach the point is the mirrored one.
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
    watercourses: &'a Watercourses,
    greatest_inflows: Vec<Option<u32>>,
}

impl<'a> ReachCurves<'a> {
    /// The curve of one reach.
    ///
    /// # Panics
    ///
    /// For a reach there is not.
    pub fn curve(&self, reach: usize) -> ReachCurve<'a> {
        let reaches = &self.watercourses.reaches;
        let followed = self.greatest_inflows[reach].map(|inflow| {
            let points = &reaches[inflow as usize].points;
            &points[points.len() - 2]
        });
        let downstream = reaches[reach]
            .downstream
            .map(|downstream| &reaches[downstream as usize].points[1]);
        ReachCurve::new(Cow::Borrowed(&reaches[reach].points), followed, downstream)
    }

    /// How many stretches between two points a reach has.
    pub fn segment_count(&self, reach: usize) -> usize {
        self.watercourses.reaches[reach].points.len() - 1
    }

    /// The place a share of the way along a reach's segment ([`ReachCurve::place_at`]).
    pub fn place_at(&self, reach: usize, segment: usize, share: f64) -> ReachPlace {
        self.curve(reach).place_at(segment, share)
    }
}

/// A reach as the section stores it: the reach, and the reach flowing into it that its curve
/// follows.
#[derive(Clone, Debug, PartialEq)]
struct StoredReach {
    reach: Reach,
    greatest_inflow: Option<u32>,
}

impl StoredReach {
    fn encode(&self, into: &mut Vec<u8>) {
        let reach = &self.reach;
        let numbers = [
            reach.points.len() as u32,
            reach.downstream.unwrap_or(NO_REACH),
            self.greatest_inflow.unwrap_or(NO_REACH),
        ];
        into.extend(numbers.into_iter().flat_map(u32::to_le_bytes));
        for point in &reach.points {
            let numbers = point
                .direction
                .into_iter()
                .chain([point.bed_elevation_m, point.flow_m3_per_s]);
            into.extend(numbers.flat_map(f32::to_le_bytes));
        }
    }

    fn encoded_len(&self) -> usize {
        REACH_BYTES + self.reach.points.len() * POINT_BYTES
    }

    /// The next reach of a piece's bytes, refusing one that could not be a reach.
    fn decode(rest: &mut ByteReader<'_>) -> io::Result<StoredReach> {
        let point_count = rest.u32()? as usize;
        let reach_or_none = |number: u32| Some(number).filter(|&reach| reach != NO_REACH);
        let (downstream, greatest_inflow) =
            (reach_or_none(rest.u32()?), reach_or_none(rest.u32()?));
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

    /// Every reach of a piece's bytes, which must be this many.
    fn decode_piece(bytes: &[u8], reach_count: usize) -> io::Result<Vec<StoredReach>> {
        let mut rest = ByteReader(bytes);
        let mut reaches = Vec::new();
        while !rest.is_empty() {
            reaches.push(StoredReach::decode(&mut rest)?);
        }
        if reaches.len() != reach_count {
            return Err(malformed(
                "a piece that does not hold the reaches it is said to",
            ));
        }
        Ok(reaches)
    }
}

/// The reaches that run in or beside each tile of a grid.
#[derive(Clone, Debug, PartialEq)]
struct ReachIndex {
    grid: CubeGrid,
    /// For each tile in grid order, where its reaches begin in `reaches`, and after the last
    /// tile where they all end.
    starts: Vec<u32>,
    /// Reach numbers, each tile's rising.
    reaches: Vec<u32>,
}

impl ReachIndex {
    /// The index of these watercourses on a grid: a reach is listed in every tile its curve
    /// is found in and the tiles round those, so in every tile it crosses.
    fn new(watercourses: &Watercourses, grid: CubeGrid) -> ReachIndex {
        let tile_width = FRAC_PI_2 / f64::from(grid.cells_per_side()) * NARROWEST_TILE_SHARE;
        let apart = tile_width / PLACES_PER_TILE_WIDTH;
        let curves = watercourses.curves();
        let mut listed: Vec<(u32, u32)> = Vec::new();
        let mut tiles_of_reach: Vec<u32> = Vec::new();
        for number in 0..watercourses.reaches.len() {
            let curve = curves.curve(number);
            for segment in 0..curve.segment_count() {
                let points = curve.points();
                let length = points[segment].place().normalize();
                let length = length.distance(points[segment + 1].place().normalize());
                let steps = (length / apart).ceil().max(1.0) as u32;
                for step in 0..=steps {
                    let share = f64::from(step) / f64::from(steps);
                    let place = curve.place_at(segment, share).direction;
                    let (face, row, column) = grid.sample_containing(place);
                    for (down, along) in
                        (-1..=1).flat_map(|down| (-1..=1).map(move |along| (down, along)))
                    {
                        let (face, row, column) = grid.wrapped_sample(
                            face,
                            i64::from(row) + down,
                            i64::from(column) + along,
                        );
                        tiles_of_reach.push(grid.sample_index(face, row, column) as u32);
                    }
                }
            }
            tiles_of_reach.sort_unstable();
            tiles_of_reach.dedup();
            listed.extend(tiles_of_reach.drain(..).map(|tile| (tile, number as u32)));
        }
        listed.sort_unstable();
        let mut starts = vec![0u32; grid.sample_count() + 1];
        for &(tile, _) in &listed {
            starts[tile as usize + 1] += 1;
        }
        for tile in 0..grid.sample_count() {
            starts[tile + 1] += starts[tile];
        }
        ReachIndex {
            grid,
            starts,
            reaches: listed.into_iter().map(|(_, reach)| reach).collect(),
        }
    }

    fn reaches_near(&self, tile: usize) -> &[u32] {
        &self.reaches[self.starts[tile] as usize..self.starts[tile + 1] as usize]
    }

    fn encode(&self) -> Vec<u8> {
        let numbers = self.starts.iter().chain(&self.reaches);
        numbers.flat_map(|number| number.to_le_bytes()).collect()
    }

    /// The index of a grid from a piece's bytes, refusing bytes that are not a start a tile
    /// and one more, starts that do not rise to the count of what follows, and a reach there
    /// is not.
    fn decode(bytes: &[u8], grid: CubeGrid, reach_count: u32) -> io::Result<ReachIndex> {
        let not_an_index = || malformed("a watercourses index that is not one");
        let start_count = grid.sample_count() + 1;
        let numbers: Vec<u32> = bytes
            .chunks_exact(size_of::<u32>())
            .map(|number| u32::from_le_bytes(number.try_into().expect("four bytes")))
            .collect();
        if !bytes.len().is_multiple_of(size_of::<u32>()) || numbers.len() < start_count {
            return Err(not_an_index());
        }
        let (starts, reaches) = numbers.split_at(start_count);
        let rises = starts.windows(2).all(|pair| pair[0] <= pair[1]);
        if starts[0] != 0 || !rises || starts[start_count - 1] as usize != reaches.len() {
            return Err(not_an_index());
        }
        if reaches.iter().any(|&reach| reach >= reach_count) {
            return Err(malformed(
                "a watercourses index naming a reach there is not",
            ));
        }
        Ok(ReachIndex {
            grid,
            starts: starts.to_vec(),
            reaches: reaches.to_vec(),
        })
    }
}

/// What the section's description says before its pieces' lengths.
struct Description {
    reach_count: u32,
    point_count: u32,
    index_grid: CubeGrid,
    /// The number of the first reach of each piece of reaches, rising from nought.
    first_reaches: Vec<u32>,
}

impl Description {
    /// How many pieces the section has: its pieces of reaches and its index.
    fn piece_count(&self) -> usize {
        self.first_reaches.len() + 1
    }

    fn encoded_len(piece_count: usize) -> io::Result<usize> {
        let first_reaches_len = (piece_count - 1) * size_of::<u32>();
        description_len_with_pieces(piece_count, DESCRIPTION_OPENING_LEN + first_reaches_len)
    }

    fn encode(&self) -> Vec<u8> {
        let opening = [
            self.reach_count,
            self.point_count,
            self.index_grid.cells_per_side(),
            self.first_reaches.len() as u32,
        ];
        let numbers = opening.iter().chain(&self.first_reaches);
        numbers.flat_map(|number| number.to_le_bytes()).collect()
    }

    /// The description from a section's, leaving the pieces' lengths unread.
    fn decode(rest: &mut ByteReader<'_>) -> io::Result<Description> {
        let (reach_count, point_count) = (rest.u32()?, rest.u32()?);
        let index_cells_per_side = rest.u32()?;
        if !(1..=MAX_INDEX_CELLS_PER_SIDE).contains(&index_cells_per_side) {
            return Err(malformed("a watercourses index of no tiles or too many"));
        }
        let piece_count = rest.u32()? as usize;
        if piece_count.saturating_mul(size_of::<u32>()) > rest.0.len() {
            return Err(malformed("watercourses in more pieces than they describe"));
        }
        let first_reaches: Vec<u32> = (0..piece_count)
            .map(|_| rest.u32())
            .collect::<io::Result<_>>()?;
        let rises = first_reaches.windows(2).all(|pair| pair[0] < pair[1]);
        let begins_at_nought = first_reaches.first().is_none_or(|&first| first == 0);
        let ends_within = first_reaches.last().is_none_or(|&last| last < reach_count);
        if !rises || !begins_at_nought || !ends_within || (reach_count > 0) != (piece_count > 0) {
            return Err(malformed(
                "pieces of reaches that do not follow one another",
            ));
        }
        Ok(Description {
            reach_count,
            point_count,
            index_grid: CubeGrid::new(index_cells_per_side),
            first_reaches,
        })
    }

    /// The piece a reach lies in and its place among that piece's reaches.
    fn piece_of(&self, reach: u32) -> (usize, usize) {
        let piece = self.first_reaches.partition_point(|&first| first <= reach) - 1;
        (piece, (reach - self.first_reaches[piece]) as usize)
    }

    /// How many reaches a piece holds.
    fn reaches_in(&self, piece: usize) -> usize {
        let end = self
            .first_reaches
            .get(piece + 1)
            .copied()
            .unwrap_or(self.reach_count);
        (end - self.first_reaches[piece]) as usize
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

fn not_watercourses() -> io::Error {
    malformed("a section named watercourses that is no watercourses")
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's watercourses with an index of the reaches near each tile of
    /// `index_grid`, refusing those [`Watercourses::validate`] refuses, more points than a
    /// file counts, an index of more than [`MAX_INDEX_CELLS_PER_SIDE`] tiles a face side, and
    /// a second.
    ///
    /// Reaches are stored in the order given, in pieces of reaches that follow one another.
    /// A reader by place inflates the pieces holding the reaches it wants, so reaches listed
    /// place by place read fastest.
    pub fn write_watercourses(
        &mut self,
        watercourses: &Watercourses,
        index_grid: CubeGrid,
    ) -> io::Result<()> {
        self.write_watercourses_in_pieces_of(watercourses, index_grid, PIECE_BYTES)
    }

    fn write_watercourses_in_pieces_of(
        &mut self,
        watercourses: &Watercourses,
        index_grid: CubeGrid,
        piece_bytes: usize,
    ) -> io::Result<()> {
        watercourses.validate()?;
        let point_count = u32::try_from(watercourses.point_count())
            .map_err(|_| malformed("more reach points than a file counts"))?;
        if index_grid.cells_per_side() > MAX_INDEX_CELLS_PER_SIDE {
            return Err(malformed("a watercourses index of no tiles or too many"));
        }
        let greatest_inflows = watercourses.greatest_inflows();
        let mut first_reaches = Vec::new();
        let mut pieces: Vec<Vec<u8>> = Vec::new();
        for (number, reach) in watercourses.reaches.iter().enumerate() {
            let is_piece_full = pieces.last().is_none_or(|piece| piece.len() >= piece_bytes);
            if is_piece_full {
                first_reaches.push(number as u32);
                pieces.push(Vec::new());
            }
            let stored = StoredReach {
                reach: reach.clone(),
                greatest_inflow: greatest_inflows[number],
            };
            let piece = pieces.last_mut().expect("a piece was begun");
            piece.reserve(stored.encoded_len());
            stored.encode(piece);
        }
        pieces.push(ReachIndex::new(watercourses, index_grid).encode());
        let description = Description {
            reach_count: watercourses.reaches.len() as u32,
            point_count,
            index_grid,
            first_reaches,
        };

        let mut described = description.encode();
        let description_len = Description::encoded_len(description.piece_count())?;
        self.begin_section(SECTION_NAME, SectionKind::Watercourses, description_len)?;
        for piece in &pieces {
            let deflated = DeflatedPiece::new(piece)?;
            self.write_piece(&deflated.deflated, u64::from(deflated.inflated_len))?;
            deflated.encode_lengths(&mut described);
        }
        self.end_section(described)
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The watercourses the file holds, none where it holds none, refusing a section of that
    /// name that is no watercourses, ones that are not what their description counts, and a
    /// reach stored as following another than the one that brings it the most water.
    pub fn watercourses(&mut self) -> io::Result<Option<Watercourses>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Watercourses {
            return Err(not_watercourses());
        }
        let (offset, section_len) = (entry.offset(), entry.deflated_len);
        let described = entry.description().to_vec();
        let mut rest = ByteReader(&described);
        let description = Description::decode(&mut rest)?;
        let locations = description.piece_locations(&mut rest, 0, section_len)?;
        let section = self.read_section_bytes(offset, section_len)?;

        let mut reaches = Vec::with_capacity(description.reach_count as usize);
        let mut followed = Vec::with_capacity(description.reach_count as usize);
        for (piece, location) in locations[..locations.len() - 1].iter().enumerate() {
            let bytes = location.inflate(&section)?;
            for stored in StoredReach::decode_piece(&bytes, description.reaches_in(piece))? {
                reaches.push(stored.reach);
                followed.push(stored.greatest_inflow);
            }
        }
        let watercourses = Watercourses { reaches };
        if watercourses.point_count() as u64 != u64::from(description.point_count) {
            return Err(malformed(
                "watercourses that are not what their description counts",
            ));
        }
        watercourses.validate()?;
        if followed != watercourses.greatest_inflows() {
            return Err(malformed(
                "a reach said to follow another than brings it the most water",
            ));
        }
        Ok(Some(watercourses))
    }
}

/// Reads a planet's watercourses by place: the reaches near a tile, and their curves, with
/// only the pieces that hold them inflated.
///
/// It holds the section's index, four bytes a tile and four for each reach listed in one. A
/// reach read alone is checked as far as it can be without the others
/// ([`PlanetReader::watercourses`] checks the whole).
pub struct WatercoursesReader<R> {
    from: R,
    description: Description,
    piece_locations: Vec<PieceLocation>,
    index: ReachIndex,
}

impl<R: ReadAt> WatercoursesReader<R> {
    /// Opens a planet's watercourses, reading their index and none of the reaches, none for
    /// a planet without any.
    pub fn open(from: R) -> io::Result<Option<Self>> {
        let planet = PlanetReader::open(PositionedReader::at_start(&from)?)?;
        let Some(entry) = planet.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Watercourses {
            return Err(not_watercourses());
        }
        let mut rest = ByteReader(entry.description());
        let description = Description::decode(&mut rest)?;
        let mut piece_locations =
            description.piece_locations(&mut rest, entry.offset(), entry.deflated_len)?;
        let index_location = piece_locations.pop().expect("a section has its index");
        let index = ReachIndex::decode(
            &index_location.inflate(&from)?,
            description.index_grid,
            description.reach_count,
        )?;
        Ok(Some(WatercoursesReader {
            from,
            description,
            piece_locations,
            index,
        }))
    }

    pub fn reach_count(&self) -> u32 {
        self.description.reach_count
    }

    /// The grid of tiles the reaches are listed by.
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
        self.index.reaches_near(tile)
    }

    /// The stored reach of a number, inflating its piece unless `pieces` holds it.
    fn stored<'p>(
        &self,
        pieces: &'p mut HashMap<usize, Vec<StoredReach>>,
        number: u32,
    ) -> io::Result<&'p StoredReach> {
        if number >= self.description.reach_count {
            return Err(malformed("a reach there is not"));
        }
        let (piece, place) = self.description.piece_of(number);
        if !pieces.contains_key(&piece) {
            let bytes = self.piece_locations[piece].inflate(&self.from)?;
            let reaches = StoredReach::decode_piece(&bytes, self.description.reaches_in(piece))?;
            pieces.insert(piece, reaches);
        }
        Ok(&pieces[&piece][place])
    }

    /// The reaches of these numbers, in the order asked, refusing a number past the last.
    pub fn reaches(&self, numbers: &[u32]) -> io::Result<Vec<Reach>> {
        let mut pieces = HashMap::new();
        numbers
            .iter()
            .map(|&number| Ok(self.stored(&mut pieces, number)?.reach.clone()))
            .collect()
    }

    /// The curves of the reaches of these numbers, in the order asked, as
    /// [`Watercourses::curves`] gives them from the whole. Each takes the reach, the reach it
    /// flows into and the reach it follows.
    pub fn curves(&self, numbers: &[u32]) -> io::Result<Vec<ReachCurve<'static>>> {
        let mut pieces = HashMap::new();
        let mut curves = Vec::with_capacity(numbers.len());
        for &number in numbers {
            let stored = self.stored(&mut pieces, number)?.clone();
            let followed = match stored.greatest_inflow {
                Some(inflow) => {
                    let points = &self.stored(&mut pieces, inflow)?.reach.points;
                    Some(points[points.len() - 2])
                }
                None => None,
            };
            let downstream = match stored.reach.downstream {
                Some(downstream) => Some(self.stored(&mut pieces, downstream)?.reach.points[1]),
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
    fn two_streams_and_a_river() -> Watercourses {
        let meeting = point(0.0, 50.0, 7.0);
        let mouth = ReachPoint {
            direction: [0.0, 0.3, 1.0],
            bed_elevation_m: 0.0,
            flow_m3_per_s: 7.0,
        };
        Watercourses {
            reaches: vec![
                Reach {
                    points: vec![point(-0.2, 300.0, 3.0), point(-0.1, 120.0, 3.5), meeting],
                    downstream: Some(2),
                },
                Reach {
                    points: vec![point(0.2, 90.0, 2.0), meeting],
                    downstream: Some(2),
                },
                Reach {
                    points: vec![meeting, mouth],
                    downstream: None,
                },
            ],
        }
    }

    const INDEX_CELLS_PER_SIDE: u32 = 16;

    fn index_grid() -> CubeGrid {
        CubeGrid::new(INDEX_CELLS_PER_SIDE)
    }

    /// A file of these watercourses, each piece of reaches begun once the last holds this
    /// many bytes.
    fn file_in_pieces_of(watercourses: &Watercourses, piece_bytes: usize) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .write_watercourses_in_pieces_of(watercourses, index_grid(), piece_bytes)
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn file_with(watercourses: Option<&Watercourses>) -> Vec<u8> {
        match watercourses {
            Some(watercourses) => file_in_pieces_of(watercourses, PIECE_BYTES),
            None => {
                let writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
                writer.finish().unwrap().into_inner()
            }
        }
    }

    fn read(file: Vec<u8>) -> io::Result<Option<Watercourses>> {
        PlanetReader::open(Cursor::new(file))?.watercourses()
    }

    #[test]
    fn watercourses_read_back_as_written_and_a_file_without_any_has_none() {
        let watercourses = two_streams_and_a_river();
        assert_eq!(
            read(file_with(Some(&watercourses))).unwrap(),
            Some(watercourses)
        );
        assert_eq!(
            read(file_with(Some(&Watercourses::default()))).unwrap(),
            Some(Watercourses::default())
        );
        assert_eq!(read(file_with(None)).unwrap(), None);
    }

    fn changed(change: impl FnOnce(&mut Watercourses)) -> Watercourses {
        let mut watercourses = two_streams_and_a_river();
        change(&mut watercourses);
        watercourses
    }

    #[test]
    fn watercourses_that_could_not_be_are_refused_by_the_writer() {
        two_streams_and_a_river().validate().unwrap();
        let not_watercourses = [
            changed(|all| all.reaches[1].points.truncate(1)),
            changed(|all| all.reaches[0].points[0].flow_m3_per_s = -1.0),
            changed(|all| all.reaches[0].points[1].bed_elevation_m = f32::NAN),
            changed(|all| all.reaches[0].points[0].direction = [0.0; 3]),
            changed(|all| all.reaches[0].points[1].bed_elevation_m = 400.0),
            changed(|all| all.reaches[0].points[1].direction = all.reaches[0].points[0].direction),
            changed(|all| all.reaches[1].downstream = Some(3)),
            changed(|all| all.reaches[1].downstream = Some(0)),
            changed(|all| all.reaches[2].downstream = Some(2)),
        ];
        for watercourses in not_watercourses {
            let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
            assert_refused(writer.write_watercourses(&watercourses, index_grid()));
        }
    }

    #[test]
    fn reaches_that_flow_round_in_a_ring_are_refused() {
        let (a, b) = (point(0.0, 10.0, 1.0), point(0.1, 10.0, 1.0));
        let ring = Watercourses {
            reaches: vec![
                Reach {
                    points: vec![a, b],
                    downstream: Some(1),
                },
                Reach {
                    points: vec![b, a],
                    downstream: Some(0),
                },
            ],
        };
        assert_refused(ring.validate());
    }

    #[test]
    fn a_second_watercourses_and_a_section_of_that_name_and_another_kind_are_refused() {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        let watercourses = two_streams_and_a_river();
        writer
            .write_watercourses(&watercourses, index_grid())
            .unwrap();
        assert_refused(writer.write_watercourses(&watercourses, index_grid()));

        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        let file = writer.finish().unwrap().into_inner();
        assert_refused(read(file.clone()));
        assert!(WatercoursesReader::open(file).is_err());
    }

    #[test]
    fn an_index_of_more_tiles_than_a_reader_holds_is_refused() {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        let too_many = CubeGrid::new(MAX_INDEX_CELLS_PER_SIDE + 1);
        assert_refused(writer.write_watercourses(&two_streams_and_a_river(), too_many));
    }

    #[test]
    fn a_piece_of_reaches_cut_short_is_refused() {
        let stored = StoredReach {
            reach: two_streams_and_a_river().reaches[0].clone(),
            greatest_inflow: None,
        };
        let mut bytes = Vec::new();
        stored.encode(&mut bytes);
        assert_eq!(StoredReach::decode_piece(&bytes, 1).unwrap(), [stored]);
        assert_refused(StoredReach::decode_piece(&bytes, 2));
        bytes.truncate(bytes.len() - POINT_BYTES);
        assert_refused(StoredReach::decode_piece(&bytes, 1));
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
    fn a_river_joined_by_a_creek() -> Watercourses {
        let meeting = point_at(0.3, 0.0, 100.0, JOINED_FLOW_M3_PER_S);
        Watercourses {
            reaches: vec![
                Reach {
                    points: vec![
                        point_at(0.3, 0.2, 400.0, SIDE_FLOW_M3_PER_S),
                        point_at(0.3, 0.1, 250.0, SIDE_FLOW_M3_PER_S),
                        meeting,
                    ],
                    downstream: Some(2),
                },
                Reach {
                    points: vec![
                        point_at(0.0, 0.0, 300.0, MAIN_FLOW_M3_PER_S),
                        point_at(0.1, 0.0, 220.0, MAIN_FLOW_M3_PER_S),
                        point_at(0.2, 0.0, 140.0, MAIN_FLOW_M3_PER_S),
                        meeting,
                    ],
                    downstream: Some(2),
                },
                Reach {
                    points: vec![
                        meeting,
                        point_at(0.4, 0.0, 60.0, JOINED_FLOW_M3_PER_S),
                        point_at(0.5, 0.0, 0.0, JOINED_FLOW_M3_PER_S),
                    ],
                    downstream: None,
                },
            ],
        }
    }

    const CREEK: usize = 0;
    const RIVER_ABOVE: usize = 1;
    const RIVER_BELOW: usize = 2;

    #[test]
    fn a_reach_passes_through_its_points_with_their_beds_and_flows() {
        let watercourses = a_river_joined_by_a_creek();
        let curves = watercourses.curves();
        let points = &watercourses.reaches[RIVER_BELOW].points;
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
        let watercourses = a_river_joined_by_a_creek();
        let curves = watercourses.curves();
        for reach in 0..watercourses.reaches.len() {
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
        let watercourses = a_river_joined_by_a_creek();
        let curves = watercourses.curves();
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
        let watercourses = a_river_joined_by_a_creek();
        let curves = watercourses.curves();
        let leaving = heading(&curves, RIVER_BELOW, 0, 0.0);
        let last_above = curves.segment_count(RIVER_ABOVE) - 1;
        let river_arriving = heading(&curves, RIVER_ABOVE, last_above, 1.0);
        let creek_arriving = heading(&curves, CREEK, curves.segment_count(CREEK) - 1, 1.0);
        assert!(river_arriving.dot(leaving) > 1.0 - 1.0e-6);
        assert!(creek_arriving.dot(leaving) < river_arriving.dot(leaving));
    }

    #[test]
    fn a_creek_turns_towards_the_way_the_river_runs_on_as_it_joins() {
        let watercourses = a_river_joined_by_a_creek();
        let curves = watercourses.curves();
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
    fn watercourses_in_many_pieces_read_back_as_written_whole_and_reach_by_reach() {
        let watercourses = a_river_joined_by_a_creek();
        let file = file_in_pieces_of(&watercourses, ONE_REACH_A_PIECE);
        assert_eq!(read(file.clone()).unwrap().as_ref(), Some(&watercourses));
        let reader = WatercoursesReader::open(file).unwrap().unwrap();
        assert_eq!(reader.piece_locations.len(), watercourses.reaches.len());
        assert_eq!(
            reader.reaches(&[2, 0, 1]).unwrap(),
            [2, 0, 1].map(|number: usize| watercourses.reaches[number].clone())
        );
        assert_refused(reader.reaches(&[3]));
    }

    #[test]
    fn a_reader_by_place_gives_each_reach_the_curve_the_whole_gives_it() {
        let watercourses = a_river_joined_by_a_creek();
        let whole = watercourses.curves();
        for piece_bytes in [ONE_REACH_A_PIECE, PIECE_BYTES] {
            let file = file_in_pieces_of(&watercourses, piece_bytes);
            let reader = WatercoursesReader::open(file).unwrap().unwrap();
            let curves = reader.curves(&[0, 1, 2]).unwrap();
            for (number, curve) in curves.iter().enumerate() {
                assert_eq!(*curve, whole.curve(number));
            }
        }
    }

    #[test]
    fn every_reach_is_listed_in_every_tile_its_curve_crosses_and_not_in_every_tile() {
        const PLACES_PER_SEGMENT: u32 = 256;
        let watercourses = a_river_joined_by_a_creek();
        let reader = WatercoursesReader::open(file_with(Some(&watercourses)))
            .unwrap()
            .unwrap();
        let grid = reader.index_grid();
        assert_eq!(grid, index_grid());
        let curves = watercourses.curves();
        for reach in 0..watercourses.reaches.len() {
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
            .filter(|&tile| !reader.index.reaches_near(tile).is_empty())
            .count();
        assert!(tiles_with_reaches > 0 && tiles_with_reaches < grid.sample_count() / 4);
        let creeks_head = watercourses.reaches[CREEK].points[0].place();
        let (face, row, column) = grid.sample_containing(creeks_head);
        assert_eq!(reader.reaches_near(face, row, column), [CREEK as u32]);
    }

    #[test]
    fn a_reach_stored_as_following_the_lesser_inflow_is_refused_when_the_whole_is_read() {
        let watercourses = a_river_joined_by_a_creek();
        let mut inflows = watercourses.greatest_inflows();
        assert_eq!(inflows[RIVER_BELOW], Some(RIVER_ABOVE as u32));
        inflows[RIVER_BELOW] = Some(CREEK as u32);
        let mut piece = Vec::new();
        for (reach, greatest_inflow) in watercourses.reaches.iter().zip(inflows) {
            let stored = StoredReach {
                reach: reach.clone(),
                greatest_inflow,
            };
            stored.encode(&mut piece);
        }
        let pieces = [piece, ReachIndex::new(&watercourses, index_grid()).encode()];
        let description = Description {
            reach_count: watercourses.reaches.len() as u32,
            point_count: watercourses.point_count() as u32,
            index_grid: index_grid(),
            first_reaches: vec![0],
        };
        let mut described = description.encode();
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        let description_len = Description::encoded_len(pieces.len()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Watercourses, description_len)
            .unwrap();
        for piece in &pieces {
            let deflated = DeflatedPiece::new(piece).unwrap();
            writer
                .write_piece(&deflated.deflated, u64::from(deflated.inflated_len))
                .unwrap();
            deflated.encode_lengths(&mut described);
        }
        writer.end_section(described).unwrap();
        assert_refused(read(writer.finish().unwrap().into_inner()));
    }
}
