//! Where a planet's water runs, river or creek: a section of its own, held as curves over the
//! sphere and not on any grid, so the same watercourses serve a ground of any width and say a
//! course finer than the ground's cells.
//!
//! The watercourses are trees of reaches. A reach is a line of points from upstream to
//! downstream with no other joining it between its ends. It ends at the sea or a sink, or
//! where it meets other reaches, and there the reach they all flow into begins, at that very
//! point. Along a reach the bed never rises. Between its points a reach runs on the curve
//! through them ([`crate::curve`]), which [`ReachCurves`] works out.

use std::io::{self, Read, Seek, Write};

use flate2::read::DeflateDecoder;
use glam::DVec3;

use crate::bytes::{ByteReader, malformed};
use crate::curve::{mirrored_through, place_between};
use crate::deflate::ParallelDeflater;
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};

/// What the watercourses' section is named.
pub const SECTION_NAME: &str = "watercourses";

/// How many bytes the section's description takes: how many reaches and how many points.
const DESCRIPTION_LEN: usize = 2 * size_of::<u32>();

/// The bytes a stored reach takes before its points: how many points, and the reach it flows
/// into.
const REACH_BYTES: usize = 2 * size_of::<u32>();

/// The bytes a stored point takes: its direction, its bed's height and its flow.
const POINT_BYTES: usize = 5 * size_of::<f32>();

/// What a reach that flows into no other stores for the reach it flows into.
const NO_REACH: u32 = u32::MAX;

/// The fewest points a reach has: where it starts and where it ends.
const MIN_REACH_POINTS: usize = 2;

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
            if reach.points.len() < MIN_REACH_POINTS {
                return Err(malformed("a reach of fewer than two points"));
            }
            let is_sound = |point: &ReachPoint| {
                point.direction.iter().all(|part| part.is_finite())
                    && point.place().try_normalize().is_some()
                    && point.bed_elevation_m.is_finite()
                    && point.flow_m3_per_s.is_finite()
                    && point.flow_m3_per_s >= 0.0
            };
            if !reach.points.iter().all(is_sound) {
                return Err(malformed("a reach point that could not be"));
            }
            let is_one_place = |pair: &[ReachPoint]| pair[0].direction == pair[1].direction;
            if reach.points.windows(2).any(is_one_place) {
                return Err(malformed("a reach through one place twice running"));
            }
            let rises = |pair: &[ReachPoint]| pair[1].bed_elevation_m > pair[0].bed_elevation_m;
            if reach.points.windows(2).any(rises) {
                return Err(malformed("a watercourse's bed rises downstream"));
            }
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

    /// The curves the reaches run on. The watercourses must be ones [`Watercourses::validate`]
    /// takes.
    pub fn curves(&self) -> ReachCurves<'_> {
        ReachCurves::new(self)
    }

    fn encode(&self) -> Vec<u8> {
        let len =
            size_of::<u32>() + self.reaches.len() * REACH_BYTES + self.point_count() * POINT_BYTES;
        let mut bytes = Vec::with_capacity(len);
        bytes.extend_from_slice(&(self.reaches.len() as u32).to_le_bytes());
        for reach in &self.reaches {
            bytes.extend_from_slice(&(reach.points.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&reach.downstream.unwrap_or(NO_REACH).to_le_bytes());
            for point in &reach.points {
                let numbers = point
                    .direction
                    .into_iter()
                    .chain([point.bed_elevation_m, point.flow_m3_per_s]);
                bytes.extend(numbers.flat_map(f32::to_le_bytes));
            }
        }
        bytes
    }

    fn decode(bytes: &[u8]) -> io::Result<Watercourses> {
        let mut rest = ByteReader(bytes);
        let reach_count = rest.u32()? as usize;
        let mut reaches = Vec::new();
        for _ in 0..reach_count {
            let point_count = rest.u32()? as usize;
            let downstream = Some(rest.u32()?).filter(|&reach| reach != NO_REACH);
            let mut points = Vec::new();
            for _ in 0..point_count {
                points.push(ReachPoint {
                    direction: [rest.f32()?, rest.f32()?, rest.f32()?],
                    bed_elevation_m: rest.f32()?,
                    flow_m3_per_s: rest.f32()?,
                });
            }
            reaches.push(Reach { points, downstream });
        }
        if !rest.is_empty() {
            return Err(malformed(
                "watercourses hold more than the reaches they count",
            ));
        }
        let watercourses = Watercourses { reaches };
        watercourses.validate()?;
        Ok(watercourses)
    }

    fn description(&self) -> Vec<u8> {
        let counts = [self.reaches.len() as u32, self.point_count() as u32];
        counts.into_iter().flat_map(u32::to_le_bytes).collect()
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

/// The curves a planet's reaches run on.
///
/// - A reach's segment `n` runs from its point `n` to the next, on the curve through the
///   points before and after them ([`place_between`]).
/// - The point after a reach's last is the second point of the reach it flows into, and the
///   point before its first is the last but one point of the reach that brings it the most
///   water, the first such by its place in the list. So a channel runs smoothly through a
///   junction. Where there is no such reach the point is the mirrored one.
/// - The bed's elevation runs straight between a segment's two points by the share along it,
///   so it never rises downstream.
/// - The flow runs straight likewise, but for the last segment of a reach that flows into
///   another: its last point holds the flow of the reach it joins, so the flow there is the
///   segment's first point's all the way.
pub struct ReachCurves<'a> {
    watercourses: &'a Watercourses,
    /// For each reach, the reach flowing into it that brings the most water.
    greatest_inflows: Vec<Option<u32>>,
}

impl<'a> ReachCurves<'a> {
    fn new(watercourses: &'a Watercourses) -> Self {
        let reaches = &watercourses.reaches;
        let own_flow = |reach: &Reach| reach.points[reach.points.len() - 2].flow_m3_per_s;
        let mut greatest_inflows: Vec<Option<u32>> = vec![None; reaches.len()];
        for (number, reach) in reaches.iter().enumerate() {
            let Some(downstream) = reach.downstream else {
                continue;
            };
            let greatest = &mut greatest_inflows[downstream as usize];
            let brings_more =
                greatest.is_none_or(|other| own_flow(reach) > own_flow(&reaches[other as usize]));
            if brings_more {
                *greatest = Some(number as u32);
            }
        }
        ReachCurves {
            watercourses,
            greatest_inflows,
        }
    }

    /// How many stretches between two points a reach has.
    pub fn segment_count(&self, reach: usize) -> usize {
        self.watercourses.reaches[reach].points.len() - 1
    }

    /// The place a share of the way along a reach's segment, nought at the segment's first
    /// point and one at its second.
    ///
    /// # Panics
    ///
    /// For a reach or a segment there is not.
    pub fn place_at(&self, reach: usize, segment: usize, share: f64) -> ReachPlace {
        let reaches = &self.watercourses.reaches;
        let (number, reach) = (reach, &reaches[reach]);
        let points = &reach.points;
        let (from, to) = (&points[segment], &points[segment + 1]);
        let before = match segment.checked_sub(1) {
            Some(before) => points[before].place(),
            None => match self.greatest_inflows[number] {
                Some(inflow) => {
                    let inflow = &reaches[inflow as usize].points;
                    inflow[inflow.len() - 2].place()
                }
                None => mirrored_through(from.place(), to.place()),
            },
        };
        let is_last_segment = segment + 2 == points.len();
        let after = match (points.get(segment + 2), reach.downstream) {
            (Some(after), _) => after.place(),
            (None, Some(downstream)) => reaches[downstream as usize].points[1].place(),
            (None, None) => mirrored_through(to.place(), from.place()),
        };
        let straight = |from: f32, to: f32| f64::from(from) + share * f64::from(to - from);
        let joins_at_its_end = is_last_segment && reach.downstream.is_some();
        ReachPlace {
            direction: place_between(before, from.place(), to.place(), after, share),
            bed_elevation_m: straight(from.bed_elevation_m, to.bed_elevation_m),
            flow_m3_per_s: if joins_at_its_end {
                f64::from(from.flow_m3_per_s)
            } else {
                straight(from.flow_m3_per_s, to.flow_m3_per_s)
            },
        }
    }
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's watercourses, refusing those [`Watercourses::validate`] refuses,
    /// more points than a file counts, and a second.
    pub fn write_watercourses(&mut self, watercourses: &Watercourses) -> io::Result<()> {
        watercourses.validate()?;
        u32::try_from(watercourses.point_count())
            .map_err(|_| malformed("more reach points than a file counts"))?;
        let inflated = watercourses.encode();
        let mut deflater = ParallelDeflater::new(Vec::new());
        deflater.write_all(&inflated)?;
        let deflated = deflater.finish()?;
        self.begin_section(SECTION_NAME, SectionKind::Watercourses, DESCRIPTION_LEN)?;
        self.write_piece(&deflated, inflated.len() as u64)?;
        self.end_section(watercourses.description())
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The watercourses the file holds, none where it holds none, refusing a section of that
    /// name that is no watercourses and ones that are not what their description counts.
    pub fn watercourses(&mut self) -> io::Result<Option<Watercourses>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Watercourses {
            return Err(malformed(
                "a section named watercourses that is no watercourses",
            ));
        }
        let mut description = ByteReader(entry.description());
        let (reach_count, point_count) = (description.u32()? as u64, description.u32()? as u64);
        let inflated_len = size_of::<u32>() as u64
            + reach_count * REACH_BYTES as u64
            + point_count * POINT_BYTES as u64;
        if !description.is_empty() || inflated_len != entry.inflated_len {
            return Err(malformed("watercourses that are not as long as they say"));
        }
        let (offset, deflated_len) = (entry.offset(), entry.deflated_len);
        let deflated = self.read_section_bytes(offset, deflated_len)?;
        let mut inflated = Vec::new();
        DeflateDecoder::new(&deflated[..])
            .take(inflated_len + 1)
            .read_to_end(&mut inflated)?;
        if inflated.len() as u64 != inflated_len {
            return Err(malformed("watercourses that are not as long as they say"));
        }
        let watercourses = Watercourses::decode(&inflated)?;
        let counted = (
            watercourses.reaches.len() as u64,
            watercourses.point_count() as u64,
        );
        if counted != (reach_count, point_count) {
            return Err(malformed(
                "watercourses that are not what their description counts",
            ));
        }
        Ok(Some(watercourses))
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

    fn file_with(watercourses: Option<&Watercourses>) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        if let Some(watercourses) = watercourses {
            writer.write_watercourses(watercourses).unwrap();
        }
        writer.finish().unwrap().into_inner()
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
            assert_refused(writer.write_watercourses(&watercourses));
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
        writer
            .write_watercourses(&two_streams_and_a_river())
            .unwrap();
        assert_refused(writer.write_watercourses(&two_streams_and_a_river()));

        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        assert_refused(read(writer.finish().unwrap().into_inner()));
    }

    #[test]
    fn watercourses_cut_short_are_refused() {
        let watercourses = two_streams_and_a_river();
        let mut inflated = watercourses.encode();
        inflated.truncate(inflated.len() - POINT_BYTES);
        assert_refused(Watercourses::decode(&inflated));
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
        let river_arriving = heading(
            &curves,
            RIVER_ABOVE,
            curves.segment_count(RIVER_ABOVE) - 1,
            1.0,
        );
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
}
