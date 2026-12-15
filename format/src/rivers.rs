//! Where a planet's rivers run: a section of its own, held as lines over the sphere and not on
//! any grid, so the same rivers serve a ground of any width and a reader can draw a channel
//! along them as finely as it likes.
//!
//! A river system is a tree of reaches. A reach is a line of points from upstream to
//! downstream with no river joining it between its ends. It ends at the sea or a sink, or
//! where it meets other reaches, and there the reach they all flow into begins, at that very
//! point. Along a reach the bed never rises.

use std::io::{self, Read, Seek, Write};

use flate2::read::DeflateDecoder;

use crate::bytes::{ByteReader, malformed};
use crate::deflate::ParallelDeflater;
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};

/// What the rivers' section is named.
pub const SECTION_NAME: &str = "rivers";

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

/// One place along a river.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RiverPoint {
    /// The direction from the planet's centre to the place, of length one.
    pub direction: [f32; 3],
    /// How high the river's bed lies there, in metres over the sea at nought. It may lie
    /// under the ground the planet's cells say: the river has cut down that far.
    pub bed_elevation_m: f32,
    /// How much water passes, in cubic metres a second, as a mean over the year.
    pub flow_m3_per_s: f32,
}

/// A stretch of river that no other joins between its ends.
#[derive(Clone, Debug, PartialEq)]
pub struct Reach {
    /// From upstream to downstream.
    pub points: Vec<RiverPoint>,
    /// Where in [`Rivers::reaches`] the reach this one flows into stands, none for one that
    /// ends at the sea or in a sink.
    pub downstream: Option<u32>,
}

/// Every river of a planet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rivers {
    pub reaches: Vec<Reach>,
}

impl Rivers {
    pub fn point_count(&self) -> usize {
        self.reaches.iter().map(|reach| reach.points.len()).sum()
    }

    /// Refuses a reach of fewer than two points, a number that is none, a flow under nought, a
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
            let is_sound = |point: &RiverPoint| {
                point.direction.iter().all(|part| part.is_finite())
                    && point.bed_elevation_m.is_finite()
                    && point.flow_m3_per_s.is_finite()
                    && point.flow_m3_per_s >= 0.0
            };
            if !reach.points.iter().all(is_sound) {
                return Err(malformed("a river point that could not be"));
            }
            let rises = |pair: &[RiverPoint]| pair[1].bed_elevation_m > pair[0].bed_elevation_m;
            if reach.points.windows(2).any(rises) {
                return Err(malformed("a river's bed rises downstream"));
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

    fn decode(bytes: &[u8]) -> io::Result<Rivers> {
        let mut rest = ByteReader(bytes);
        let reach_count = rest.u32()? as usize;
        let mut reaches = Vec::new();
        for _ in 0..reach_count {
            let point_count = rest.u32()? as usize;
            let downstream = Some(rest.u32()?).filter(|&reach| reach != NO_REACH);
            let mut points = Vec::new();
            for _ in 0..point_count {
                points.push(RiverPoint {
                    direction: [rest.f32()?, rest.f32()?, rest.f32()?],
                    bed_elevation_m: rest.f32()?,
                    flow_m3_per_s: rest.f32()?,
                });
            }
            reaches.push(Reach { points, downstream });
        }
        if !rest.is_empty() {
            return Err(malformed("rivers hold more than the reaches they count"));
        }
        let rivers = Rivers { reaches };
        rivers.validate()?;
        Ok(rivers)
    }

    fn description(&self) -> Vec<u8> {
        let counts = [self.reaches.len() as u32, self.point_count() as u32];
        counts.into_iter().flat_map(u32::to_le_bytes).collect()
    }
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's rivers, refusing those [`Rivers::validate`] refuses, more points
    /// than a file counts, and a second.
    pub fn write_rivers(&mut self, rivers: &Rivers) -> io::Result<()> {
        rivers.validate()?;
        u32::try_from(rivers.point_count())
            .map_err(|_| malformed("more river points than a file counts"))?;
        let inflated = rivers.encode();
        let mut deflater = ParallelDeflater::new(Vec::new());
        deflater.write_all(&inflated)?;
        let deflated = deflater.finish()?;
        self.begin_section(SECTION_NAME, SectionKind::Rivers, DESCRIPTION_LEN)?;
        self.write_piece(&deflated, inflated.len() as u64)?;
        self.end_section(rivers.description())
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The rivers the file holds, none where it holds none, refusing a section of that name
    /// that is no rivers and rivers that are not what their description counts.
    pub fn rivers(&mut self) -> io::Result<Option<Rivers>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Rivers {
            return Err(malformed("a section named rivers that is no rivers"));
        }
        let mut description = ByteReader(entry.description());
        let (reach_count, point_count) = (description.u32()? as u64, description.u32()? as u64);
        let inflated_len = size_of::<u32>() as u64
            + reach_count * REACH_BYTES as u64
            + point_count * POINT_BYTES as u64;
        if !description.is_empty() || inflated_len != entry.inflated_len {
            return Err(malformed("rivers that are not as long as they say"));
        }
        let (offset, deflated_len) = (entry.offset(), entry.deflated_len);
        let deflated = self.read_section_bytes(offset, deflated_len)?;
        let mut inflated = Vec::new();
        DeflateDecoder::new(&deflated[..])
            .take(inflated_len + 1)
            .read_to_end(&mut inflated)?;
        if inflated.len() as u64 != inflated_len {
            return Err(malformed("rivers that are not as long as they say"));
        }
        let rivers = Rivers::decode(&inflated)?;
        if (rivers.reaches.len() as u64, rivers.point_count() as u64) != (reach_count, point_count)
        {
            return Err(malformed(
                "rivers that are not what their description counts",
            ));
        }
        Ok(Some(rivers))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::planet::tests::{assert_refused, header};

    fn point(x: f32, bed_elevation_m: f32, flow_m3_per_s: f32) -> RiverPoint {
        RiverPoint {
            direction: [x, 0.0, 1.0],
            bed_elevation_m,
            flow_m3_per_s,
        }
    }

    /// Two streams that meet and run on to the sea as one.
    fn two_streams_and_a_river() -> Rivers {
        let meeting = point(0.0, 50.0, 7.0);
        Rivers {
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
                    points: vec![meeting, point(0.0, 0.0, 7.0)],
                    downstream: None,
                },
            ],
        }
    }

    fn file_with(rivers: Option<&Rivers>) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        if let Some(rivers) = rivers {
            writer.write_rivers(rivers).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    fn read(file: Vec<u8>) -> io::Result<Option<Rivers>> {
        PlanetReader::open(Cursor::new(file))?.rivers()
    }

    #[test]
    fn rivers_read_back_as_written_and_a_file_without_any_has_none() {
        let rivers = two_streams_and_a_river();
        assert_eq!(read(file_with(Some(&rivers))).unwrap(), Some(rivers));
        assert_eq!(
            read(file_with(Some(&Rivers::default()))).unwrap(),
            Some(Rivers::default())
        );
        assert_eq!(read(file_with(None)).unwrap(), None);
    }

    fn changed(change: impl FnOnce(&mut Rivers)) -> Rivers {
        let mut rivers = two_streams_and_a_river();
        change(&mut rivers);
        rivers
    }

    #[test]
    fn rivers_that_could_not_be_are_refused_by_the_writer() {
        two_streams_and_a_river().validate().unwrap();
        let not_rivers = [
            changed(|rivers| rivers.reaches[1].points.truncate(1)),
            changed(|rivers| rivers.reaches[0].points[0].flow_m3_per_s = -1.0),
            changed(|rivers| rivers.reaches[0].points[1].bed_elevation_m = f32::NAN),
            changed(|rivers| rivers.reaches[0].points[1].bed_elevation_m = 400.0),
            changed(|rivers| rivers.reaches[1].downstream = Some(3)),
            changed(|rivers| rivers.reaches[1].downstream = Some(0)),
            changed(|rivers| rivers.reaches[2].downstream = Some(2)),
        ];
        for rivers in not_rivers {
            let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
            assert_refused(writer.write_rivers(&rivers));
        }
    }

    #[test]
    fn reaches_that_flow_round_in_a_ring_are_refused() {
        let (a, b) = (point(0.0, 10.0, 1.0), point(0.1, 10.0, 1.0));
        let ring = Rivers {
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
    fn a_second_rivers_and_a_section_named_rivers_of_another_kind_are_refused() {
        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer.write_rivers(&two_streams_and_a_river()).unwrap();
        assert_refused(writer.write_rivers(&two_streams_and_a_river()));

        let mut writer = PlanetWriter::begin(Cursor::new(Vec::new()), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        assert_refused(read(writer.finish().unwrap().into_inner()));
    }

    #[test]
    fn rivers_cut_short_are_refused() {
        let rivers = two_streams_and_a_river();
        let mut inflated = rivers.encode();
        inflated.truncate(inflated.len() - POINT_BYTES);
        assert_refused(Rivers::decode(&inflated));
    }
}
