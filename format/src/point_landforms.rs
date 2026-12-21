//! Places on the sphere the ground's cells round off: a section of points, each of a kind the
//! section names and with the height the place stands at. A summit is a ridge's high point,
//! a pass the low point of a ridge between two summits, and fine detail puts the peak or the
//! saddle there.
//!
//! The section is read whole ([`PlanetReader::point_landforms`]) or by place
//! ([`PointLandformReader`]): its points lie in pieces deflated apart, and an index over a grid
//! of tiles of the section's own says which lie in each tile. A point is listed in the one tile
//! it lies in, so a reader after the points near a place reads the tiles round it as well.
//!
//! Kept apart from the lines of [`crate::landforms`] so a reader that knows only those still
//! opens a file with points, passing over a section of a kind it does not know.

use std::collections::HashMap;
use std::io::{self, Read, Seek, Write};

use glam::DVec3;

use crate::bytes::{ByteReader, encode_text, malformed};
use crate::cube::{CubeGrid, Face};
use crate::landforms::{kind_number, validate_kinds};
use crate::pieces::{DeflatedPiece, PieceLocation, description_len_with_pieces};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};
use crate::tile_index::{
    PIECE_BYTES, PieceRun, TileLists, check_index_grid, decode_index_grid, decode_piece,
    not_an_index,
};

/// What the point landforms' section is named.
pub const SECTION_NAME: &str = "point landforms";

/// The kind of point at a ridge's high point, higher than the crests round it.
pub const SUMMIT: &str = "summit";

/// The kind of point where a ridge dips lowest between two summits.
pub const PASS: &str = "pass";

/// The bytes a stored point takes: its kind, its direction and its height.
const POINT_BYTES: usize = size_of::<u8>() + 4 * size_of::<f32>();

/// A landform at a point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointLandform {
    /// Where the point's kind stands in [`PointLandforms::kinds`].
    pub kind: u8,
    /// The direction from the planet's centre to the place, of any length but nought.
    pub direction: [f32; 3],
    /// How high the place stands, in metres over the sea.
    pub elevation_m: f32,
}

impl PointLandform {
    /// The point's direction, of length one.
    pub fn place(&self) -> DVec3 {
        DVec3::from(self.direction.map(f64::from)).normalize()
    }

    /// Refuses a kind past `kind_count`, a number that is none and a direction of length
    /// nought.
    fn validate(&self, kind_count: usize) -> io::Result<()> {
        if usize::from(self.kind) >= kind_count {
            return Err(malformed("a point landformof a kind there is not"));
        }
        let is_finite = self.direction.iter().all(|part| part.is_finite())
            && self.elevation_m.is_finite();
        let length = DVec3::from(self.direction.map(f64::from)).length();
        if !is_finite || length == 0.0 || !length.is_finite() {
            return Err(malformed("a point landformthat could not be"));
        }
        Ok(())
    }

    fn encode(&self, into: &mut Vec<u8>) {
        into.reserve(POINT_BYTES);
        into.push(self.kind);
        let numbers = self.direction.iter().chain([&self.elevation_m]);
        into.extend(numbers.flat_map(|number| number.to_le_bytes()));
    }

    /// The next point of a piece's bytes, refusing one that could not be a point among this
    /// many kinds.
    fn decode(rest: &mut ByteReader<'_>, kind_count: usize) -> io::Result<PointLandform> {
        let point = PointLandform {
            kind: rest.u8()?,
            direction: [rest.f32()?, rest.f32()?, rest.f32()?],
            elevation_m: rest.f32()?,
        };
        point.validate(kind_count)?;
        Ok(point)
    }
}

/// A planet's point landforms and the kinds they are of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PointLandforms {
    /// The kinds' names, a point naming one by its place here. No name is empty or listed
    /// twice.
    pub kinds: Vec<String>,
    pub points: Vec<PointLandform>,
}

impl PointLandforms {
    /// Where a kind of this name stands in [`Self::kinds`], none for a kind not named.
    pub fn kind_number(&self, name: &str) -> Option<u8> {
        kind_number(&self.kinds, name)
    }

    /// Refuses more kinds than a byte numbers, a kind's name empty or listed twice, and a
    /// point of a kind not named, with a number that is none or a direction of length nought.
    pub fn validate(&self) -> io::Result<()> {
        validate_kinds(&self.kinds)?;
        self.points
            .iter()
            .try_for_each(|point| point.validate(self.kinds.len()))
    }
}

/// The points that lie in each tile of a grid, each in the one tile it lies in.
fn index(points: &PointLandforms, grid: CubeGrid) -> TileLists {
    let listed = points.points.iter().enumerate().map(|(number, point)| {
        let (face, row, column) = grid.sample_containing(point.place());
        (grid.sample_index(face, row, column) as u32, number as u32)
    });
    TileLists::new(grid.sample_count(), listed.collect())
}

/// What the section's description says before its pieces' lengths.
struct Description {
    index_grid: CubeGrid,
    kinds: Vec<String>,
    points: PieceRun,
}

impl Description {
    /// How many pieces the section has: its pieces of points and its index.
    fn piece_count(&self) -> usize {
        self.points.piece_count() + 1
    }

    fn encode(&self) -> io::Result<Vec<u8>> {
        let opening = [
            self.points.count,
            self.index_grid.cells_per_side(),
            self.points.piece_count() as u32,
        ];
        let mut bytes: Vec<u8> = opening.iter().flat_map(|n| n.to_le_bytes()).collect();
        bytes.push(self.kinds.len() as u8);
        for kind in &self.kinds {
            encode_text(&mut bytes, kind)?;
        }
        bytes.extend(
            self.points
                .first_numbers
                .iter()
                .flat_map(|number| number.to_le_bytes()),
        );
        Ok(bytes)
    }

    /// The description from a section's, leaving the pieces' lengths unread.
    fn decode(rest: &mut ByteReader<'_>) -> io::Result<Description> {
        let point_count = rest.u32()?;
        let index_grid = decode_index_grid(rest)?;
        let piece_count = rest.u32()? as usize;
        let kinds = (0..rest.u8()?)
            .map(|_| rest.text())
            .collect::<io::Result<Vec<String>>>()?;
        Ok(Description {
            index_grid,
            kinds,
            points: PieceRun::decode(rest, point_count, piece_count)?,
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

    /// The points of a piece's bytes.
    fn decode_points(&self, piece: usize, bytes: &[u8]) -> io::Result<Vec<PointLandform>> {
        let kind_count = self.kinds.len();
        let decode = |rest: &mut ByteReader<'_>| PointLandform::decode(rest, kind_count);
        decode_piece(bytes, self.points.count_in(piece), decode)
    }
}

fn not_point_landforms() -> io::Error {
    malformed("a section named point landforms that is no point landforms")
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's point landforms with an index of the points in each tile of
    /// `index_grid`, refusing points [`PointLandforms::validate`] refuses, more points than a
    /// file counts, an index of more than
    /// [`MAX_INDEX_CELLS_PER_SIDE`](crate::water::MAX_INDEX_CELLS_PER_SIDE) tiles a face side,
    /// and a second.
    ///
    /// Points are stored in the order given, in pieces that follow one another. A reader by
    /// place inflates the pieces holding the points it wants, so points listed place by place
    /// read fastest.
    pub fn write_point_landforms(
        &mut self,
        points: &PointLandforms,
        index_grid: CubeGrid,
    ) -> io::Result<()> {
        points.validate()?;
        let point_count = u32::try_from(points.points.len())
            .map_err(|_| malformed("more point landforms than a file counts"))?;
        check_index_grid(index_grid)?;
        let (run, mut pieces) = PieceRun::cut(point_count, PIECE_BYTES, |number, into| {
            points.points[number as usize].encode(into);
        });
        let mut index_bytes = Vec::new();
        index(points, index_grid).encode(&mut index_bytes);
        pieces.push(index_bytes);
        let description = Description {
            index_grid,
            kinds: points.kinds.clone(),
            points: run,
        };
        let mut described = description.encode()?;
        let described_len = description_len_with_pieces(pieces.len(), described.len())?;
        self.begin_section(SECTION_NAME, SectionKind::PointLandforms, described_len)?;
        for piece in &pieces {
            let deflated = DeflatedPiece::new(piece)?;
            self.write_piece(&deflated.deflated, u64::from(deflated.inflated_len))?;
            deflated.encode_lengths(&mut described);
        }
        self.end_section(described)
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The point landforms the file holds, none where it holds none, refusing a section of
    /// that name that is no point landforms and points [`PointLandforms::validate`] refuses.
    pub fn point_landforms(&mut self) -> io::Result<Option<PointLandforms>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::PointLandforms {
            return Err(not_point_landforms());
        }
        let (offset, section_len) = (entry.offset(), entry.deflated_len);
        let described = entry.description().to_vec();
        let mut rest = ByteReader(&described);
        let description = Description::decode(&mut rest)?;
        let locations = description.piece_locations(&mut rest, 0, section_len)?;
        let section = self.read_section_bytes(offset, section_len)?;
        let piece_count = description.points.piece_count();
        let mut points = Vec::with_capacity(description.points.count as usize);
        for (piece, location) in locations[..piece_count].iter().enumerate() {
            points.extend(description.decode_points(piece, &location.inflate(&section)?)?);
        }
        let points = PointLandforms {
            kinds: description.kinds,
            points,
        };
        points.validate()?;
        Ok(Some(points))
    }
}

/// Reads a planet's point landforms by place: the points in a tile, with only the pieces that
/// hold them inflated.
///
/// It holds the section's index: four bytes a tile, and four for each point.
pub struct PointLandformReader<R> {
    from: R,
    description: Description,
    /// Where the pieces of points lie.
    piece_locations: Vec<PieceLocation>,
    index: TileLists,
}

impl<R: ReadAt> PointLandformReader<R> {
    /// Opens a planet's point landforms, reading its index and no point, none for a planet
    /// without a point landforms section.
    pub fn open(from: R) -> io::Result<Option<Self>> {
        let planet = PlanetReader::open(PositionedReader::at_start(&from)?)?;
        let Some(entry) = planet.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::PointLandforms {
            return Err(not_point_landforms());
        }
        let mut rest = ByteReader(entry.description());
        let description = Description::decode(&mut rest)?;
        let mut piece_locations =
            description.piece_locations(&mut rest, entry.offset(), entry.deflated_len)?;
        let index_location = piece_locations.pop().expect("a section has its index");
        let index_bytes = index_location.inflate(&from)?;
        let mut index_rest = ByteReader(&index_bytes);
        let tile_count = description.index_grid.sample_count();
        let index = TileLists::decode(&mut index_rest, tile_count, description.points.count)?;
        if !index_rest.is_empty() {
            return Err(not_an_index());
        }
        Ok(Some(PointLandformReader {
            from,
            description,
            piece_locations,
            index,
        }))
    }

    pub fn point_count(&self) -> u32 {
        self.description.points.count
    }

    /// The kinds' names, a point naming one by its place here.
    pub fn kinds(&self) -> &[String] {
        &self.description.kinds
    }

    /// The grid of tiles the points are listed by.
    pub fn index_grid(&self) -> CubeGrid {
        self.description.index_grid
    }

    /// The numbers of the points that lie in a tile of [`Self::index_grid`], rising.
    ///
    /// # Panics
    ///
    /// For a tile off its face.
    pub fn points_in(&self, face: Face, row: u32, column: u32) -> &[u32] {
        let tile = self.description.index_grid.sample_index(face, row, column);
        self.index.of_tile(tile)
    }

    /// The points of these numbers, in the order asked, refusing a number past the last.
    pub fn points(&self, numbers: &[u32]) -> io::Result<Vec<PointLandform>> {
        let run = &self.description.points;
        let mut pieces: HashMap<usize, Vec<PointLandform>> = HashMap::new();
        numbers
            .iter()
            .map(|&number| {
                if number >= run.count {
                    return Err(malformed("a point landformthere is not"));
                }
                let (piece, place) = run.piece_of(number);
                if !pieces.contains_key(&piece) {
                    let bytes = self.piece_locations[piece].inflate(&self.from)?;
                    pieces.insert(piece, self.description.decode_points(piece, &bytes)?);
                }
                Ok(pieces[&piece][place])
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::planet::tests::{assert_refused, header};

    const ELEVATION_M: f32 = 1200.0;
    /// How many points the test section holds, enough to fill more than one piece.
    const POINT_COUNT: usize = 2 * PIECE_BYTES / POINT_BYTES;

    fn point(kind: u8, longitude_rad: f32, latitude_rad: f32) -> PointLandform {
        PointLandform {
            kind,
            direction: [
                longitude_rad.cos() * latitude_rad.cos(),
                longitude_rad.sin() * latitude_rad.cos(),
                latitude_rad.sin(),
            ],
            elevation_m: ELEVATION_M,
        }
    }

    /// Points of both kinds spread round the sphere in a spiral, over every face.
    fn point_landforms() -> PointLandforms {
        let points = (0..POINT_COUNT)
            .map(|number| {
                let share = (number as f32 + 0.5) / POINT_COUNT as f32;
                let latitude_rad = (1.0 - 2.0 * share).asin();
                let longitude_rad = number as f32 * 2.4;
                point((number % 2) as u8, longitude_rad, latitude_rad)
            })
            .collect();
        PointLandforms {
            kinds: vec![SUMMIT.to_owned(), PASS.to_owned()],
            points,
        }
    }

    fn index_grid() -> CubeGrid {
        CubeGrid::new(16)
    }

    fn file_with(points: &PointLandforms) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer.write_point_landforms(points, index_grid()).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn points_read_back_as_written_whole_and_one_by_one() {
        let points = point_landforms();
        let file = file_with(&points);
        let mut reader = PlanetReader::open(Cursor::new(file.clone())).unwrap();
        assert_eq!(reader.point_landforms().unwrap(), Some(points.clone()));
        let by_place = PointLandformReader::open(file).unwrap().unwrap();
        assert!(by_place.piece_locations.len() > 1, "the points fill one piece");
        assert_eq!(by_place.kinds(), points.kinds);
        assert_eq!(by_place.point_count(), points.points.len() as u32);
        let last = points.points.len() as u32 - 1;
        assert_eq!(
            by_place.points(&[last, 0, 7]).unwrap(),
            vec![points.points[last as usize], points.points[0], points.points[7]]
        );
        assert_refused(by_place.points(&[last + 1]).map(drop));
    }

    #[test]
    fn a_planet_without_point_landforms_reads_none() {
        let file = PlanetWriter::begin(Vec::new(), &header())
            .unwrap()
            .finish()
            .unwrap();
        let mut reader = PlanetReader::open(Cursor::new(file.clone())).unwrap();
        assert_eq!(reader.point_landforms().unwrap(), None);
        assert!(PointLandformReader::open(file).unwrap().is_none());
    }

    #[test]
    fn every_point_is_listed_in_the_tile_it_lies_in_and_no_other() {
        let points = point_landforms();
        let reader = PointLandformReader::open(file_with(&points))
            .unwrap()
            .unwrap();
        let grid = reader.index_grid();
        let mut listings = 0;
        for face in Face::ALL {
            for row in 0..grid.cells_per_side() {
                for column in 0..grid.cells_per_side() {
                    for &number in reader.points_in(face, row, column) {
                        let place = points.points[number as usize].place();
                        assert_eq!(grid.sample_containing(place), (face, row, column));
                        listings += 1;
                    }
                }
            }
        }
        assert_eq!(listings, points.points.len());
    }

    fn refused(change: impl FnOnce(&mut PointLandforms)) {
        let mut points = point_landforms();
        change(&mut points);
        assert_refused(points.validate());
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        assert_refused(writer.write_point_landforms(&points, index_grid()));
    }

    #[test]
    fn points_that_could_not_be_are_refused() {
        refused(|points| points.points[3].direction[1] = f32::NAN);
        refused(|points| points.points[3].direction = [0.0; 3]);
        refused(|points| points.points[3].elevation_m = f32::INFINITY);
        refused(|points| points.points[3].kind = 2);
        refused(|points| points.kinds[1] = SUMMIT.to_owned());
        refused(|points| points.kinds[1] = String::new());
        let mut below_the_sea = point_landforms();
        below_the_sea.points[3].elevation_m = -ELEVATION_M;
        below_the_sea.validate().unwrap();
    }

    #[test]
    fn a_kind_is_found_by_its_name() {
        let points = point_landforms();
        assert_eq!(points.kind_number(SUMMIT), Some(0));
        assert_eq!(points.kind_number(PASS), Some(1));
        assert_eq!(points.kind_number("vent"), None);
    }

    #[test]
    fn a_section_named_point_landforms_of_another_kind_is_refused() {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        let file = writer.finish().unwrap();
        let mut reader = PlanetReader::open(Cursor::new(file.clone())).unwrap();
        assert_refused(reader.point_landforms().map(drop));
        assert_refused(PointLandformReader::open(file).map(drop));
    }
}
