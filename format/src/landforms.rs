//! Where the ground does something its cells' means cannot say: a section of lines over the
//! sphere, each of a kind the section names. A cliff is a drop the cells spread over their
//! width standing there as a face, and fine detail puts the face on the line. A ridge is a
//! crest the cells round off, and a valley floor the trough between two slopes.
//!
//! A line runs on the curve through its points ([`crate::curve`]), open or closed back onto its
//! first point. Each point has a top and a foot, the top no lower, and what the two are is the
//! kind's: for a cliff the face's top and foot, the foot on the line's right seen from outside
//! the planet ([`Curve::right_at`]); for a ridge the crest and the ground beside it on both
//! sides; for a valley floor the ground beside it on both sides and the floor.
//!
//! The section is read whole ([`PlanetReader::landforms`]) or by place ([`LandformReader`]):
//! its lines lie in pieces deflated apart, and an index over a grid of tiles of the section's
//! own says which run in or beside each tile.

use std::collections::{HashMap, HashSet};
use std::io::{self, Read, Seek, Write};

use glam::DVec3;

use crate::bytes::{ByteReader, encode_text, malformed};
use crate::cube::{CubeGrid, Face};
use crate::curve::Curve;
use crate::pieces::{DeflatedPiece, PieceLocation, description_len_with_pieces};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};
use crate::tile_index::{
    PIECE_BYTES, PieceRun, TileLists, check_index_grid, decode_index_grid, decode_piece,
    line_tiles, not_an_index,
};

/// What the landforms' section is named.
pub const SECTION_NAME: &str = "landforms";

/// The kind of line where the ground drops as a face from its top to its foot.
pub const CLIFF: &str = "cliff";

/// The kind of line along a crest: its top is the crest, its foot the mean of the ground either
/// side of it, as far out as the writer takes the ridge to reach.
pub const RIDGE: &str = "ridge";

/// The kind of line along a trough: its top is the mean of the ground either side of it, as far
/// out as the writer takes the valley to reach, its foot the floor.
pub const VALLEY_FLOOR: &str = "valley floor";

/// The bytes a stored line takes before its points: how many points, its kind, and whether it
/// closes back onto its first point.
const LINE_BYTES: usize = size_of::<u32>() + 2 * size_of::<u8>();

/// The bytes a stored point takes: its direction and its two heights.
const POINT_BYTES: usize = 5 * size_of::<f32>();

/// One point of a landform line.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LandformPoint {
    /// The direction from the planet's centre to the place.
    pub direction: [f32; 3],
    /// The higher of the point's two heights, in metres over the sea, as its kind says.
    pub top_elevation_m: f32,
    /// The lower, no higher than the top.
    pub foot_elevation_m: f32,
}

impl LandformPoint {
    /// The point's direction, of length one.
    pub fn place(&self) -> DVec3 {
        DVec3::from(self.direction.map(f64::from)).normalize()
    }
}

/// A line of one kind of landform.
#[derive(Clone, Debug, PartialEq)]
pub struct LandformLine {
    /// Where the line's kind stands in [`Landforms::kinds`].
    pub kind: u8,
    /// Whether the line runs on from its last point back to its first: a cliff round a mesa.
    pub is_closed: bool,
    pub points: Vec<LandformPoint>,
}

impl LandformLine {
    /// The curve the line runs on. The line must be one [`Landforms::validate`] takes.
    pub fn curve(&self) -> Curve {
        self.curve_or_refusal()
            .expect("the line is one a landforms section takes")
    }

    fn curve_or_refusal(&self) -> io::Result<Curve> {
        let places: Vec<DVec3> = self
            .points
            .iter()
            .map(|point| DVec3::from(point.direction.map(f64::from)))
            .collect();
        Curve::new(&places, self.is_closed)
    }

    /// Refuses what can be told of a line without the rest: a kind past `kind_count`, a number
    /// that is none, a top under its foot, and a curve [`Curve::new`] refuses.
    fn validate_alone(&self, kind_count: usize) -> io::Result<()> {
        if usize::from(self.kind) >= kind_count {
            return Err(malformed("a landform of a kind there is not"));
        }
        let is_sound = |point: &LandformPoint| {
            point.direction.iter().all(|part| part.is_finite())
                && point.top_elevation_m.is_finite()
                && point.foot_elevation_m.is_finite()
        };
        if !self.points.iter().all(is_sound) {
            return Err(malformed("a landform point that could not be"));
        }
        if self
            .points
            .iter()
            .any(|point| point.top_elevation_m < point.foot_elevation_m)
        {
            return Err(malformed("a landform whose top lies under its foot"));
        }
        self.curve_or_refusal().map(drop)
    }

    fn encode(&self, into: &mut Vec<u8>) {
        into.reserve(LINE_BYTES + self.points.len() * POINT_BYTES);
        into.extend_from_slice(&(self.points.len() as u32).to_le_bytes());
        into.push(self.kind);
        into.push(u8::from(self.is_closed));
        for point in &self.points {
            let numbers = point
                .direction
                .iter()
                .chain([&point.top_elevation_m, &point.foot_elevation_m]);
            into.extend(numbers.flat_map(|number| number.to_le_bytes()));
        }
    }

    /// The next line of a piece's bytes, refusing one that could not be a line among this many
    /// kinds.
    fn decode(rest: &mut ByteReader<'_>, kind_count: usize) -> io::Result<LandformLine> {
        let point_count = rest.u32()? as usize;
        let kind = rest.u8()?;
        let is_closed = match rest.u8()? {
            0 => false,
            1 => true,
            _ => return Err(malformed("a landform point that could not be")),
        };
        if point_count.saturating_mul(POINT_BYTES) > rest.0.len() {
            return Err(malformed(
                "a landform line of more points than its piece holds",
            ));
        }
        let points = (0..point_count)
            .map(|_| {
                Ok(LandformPoint {
                    direction: [rest.f32()?, rest.f32()?, rest.f32()?],
                    top_elevation_m: rest.f32()?,
                    foot_elevation_m: rest.f32()?,
                })
            })
            .collect::<io::Result<_>>()?;
        let line = LandformLine {
            kind,
            is_closed,
            points,
        };
        line.validate_alone(kind_count)?;
        Ok(line)
    }
}

/// A planet's landform lines and the kinds they are of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Landforms {
    /// The kinds' names, a line naming one by its place here. No name is empty or listed twice.
    pub kinds: Vec<String>,
    pub lines: Vec<LandformLine>,
}

impl Landforms {
    /// Where a kind of this name stands in [`Self::kinds`], none for a kind not named.
    pub fn kind_number(&self, name: &str) -> Option<u8> {
        kind_number(&self.kinds, name)
    }

    /// Refuses more kinds than a byte numbers, a kind's name empty or listed twice, and any
    /// line [`LandformLine`] refuses alone: a kind not named, a number that is none, a top
    /// under its foot, fewer points than its curve has or a point twice running.
    pub fn validate(&self) -> io::Result<()> {
        validate_kinds(&self.kinds)?;
        self.lines
            .iter()
            .try_for_each(|line| line.validate_alone(self.kinds.len()))
    }

    fn point_count(&self) -> usize {
        self.lines.iter().map(|line| line.points.len()).sum()
    }
}

/// Where a kind of this name stands in a list of landform kinds, none for a kind not named.
pub(crate) fn kind_number(kinds: &[String], name: &str) -> Option<u8> {
    kinds
        .iter()
        .position(|kind| kind == name)
        .map(|place| place as u8)
}

/// Refuses a list of landform kinds longer than a byte numbers, or with a name empty or listed
/// twice.
pub(crate) fn validate_kinds(kinds: &[String]) -> io::Result<()> {
    if kinds.len() > usize::from(u8::MAX) {
        return Err(malformed("more landform kinds than a byte numbers"));
    }
    let distinct: HashSet<&str> = kinds.iter().map(String::as_str).collect();
    if distinct.len() != kinds.len() || distinct.contains("") {
        return Err(malformed("a landform kind that is empty or named twice"));
    }
    Ok(())
}

/// The lines that run in or beside each tile of a grid. A line is listed in every tile its
/// curve is found in and the tiles round those, so in every tile it crosses.
fn index(landforms: &Landforms, grid: CubeGrid) -> TileLists {
    let mut listed: Vec<(u32, u32)> = Vec::new();
    for (number, line) in landforms.lines.iter().enumerate() {
        let curve = line.curve();
        let mut places = curve.points().to_vec();
        if curve.is_closed() {
            places.push(places[0]);
        }
        let tiles = line_tiles(grid, &places, |segment, share| {
            curve.place_at(segment, share)
        });
        listed.extend(tiles.into_iter().map(|tile| (tile, number as u32)));
    }
    TileLists::new(grid.sample_count(), listed)
}

/// What the section's description says before its pieces' lengths.
struct Description {
    point_count: u32,
    index_grid: CubeGrid,
    kinds: Vec<String>,
    lines: PieceRun,
}

impl Description {
    /// How many pieces the section has: its pieces of lines and its index.
    fn piece_count(&self) -> usize {
        self.lines.piece_count() + 1
    }

    fn encode(&self) -> io::Result<Vec<u8>> {
        let opening = [
            self.lines.count,
            self.point_count,
            self.index_grid.cells_per_side(),
            self.lines.piece_count() as u32,
        ];
        let mut bytes: Vec<u8> = opening.iter().flat_map(|n| n.to_le_bytes()).collect();
        bytes.push(self.kinds.len() as u8);
        for kind in &self.kinds {
            encode_text(&mut bytes, kind)?;
        }
        bytes.extend(
            self.lines
                .first_numbers
                .iter()
                .flat_map(|number| number.to_le_bytes()),
        );
        Ok(bytes)
    }

    /// The description from a section's, leaving the pieces' lengths unread.
    fn decode(rest: &mut ByteReader<'_>) -> io::Result<Description> {
        let (line_count, point_count) = (rest.u32()?, rest.u32()?);
        let index_grid = decode_index_grid(rest)?;
        let piece_count = rest.u32()? as usize;
        let kinds = (0..rest.u8()?)
            .map(|_| rest.text())
            .collect::<io::Result<Vec<String>>>()?;
        Ok(Description {
            point_count,
            index_grid,
            kinds,
            lines: PieceRun::decode(rest, line_count, piece_count)?,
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

fn not_landforms() -> io::Error {
    malformed("a section named landforms that is no landforms")
}

impl<W: Write> PlanetWriter<W> {
    /// Writes the planet's landforms with an index of the lines near each tile of
    /// `index_grid`, refusing landforms [`Landforms::validate`] refuses, more points than a
    /// file counts, an index of more than
    /// [`MAX_INDEX_CELLS_PER_SIDE`](crate::water::MAX_INDEX_CELLS_PER_SIDE) tiles a face side,
    /// and a second.
    ///
    /// Lines are stored in the order given, in pieces of lines that follow one another. A
    /// reader by place inflates the pieces holding the lines it wants, so lines listed place
    /// by place read fastest.
    pub fn write_landforms(
        &mut self,
        landforms: &Landforms,
        index_grid: CubeGrid,
    ) -> io::Result<()> {
        landforms.validate()?;
        let point_count = u32::try_from(landforms.point_count())
            .map_err(|_| malformed("more landform points than a file counts"))?;
        let line_count = u32::try_from(landforms.lines.len())
            .map_err(|_| malformed("more landform lines than a file counts"))?;
        check_index_grid(index_grid)?;
        let (lines, mut pieces) = PieceRun::cut(line_count, PIECE_BYTES, |number, into| {
            landforms.lines[number as usize].encode(into);
        });
        let mut index_bytes = Vec::new();
        index(landforms, index_grid).encode(&mut index_bytes);
        pieces.push(index_bytes);
        let description = Description {
            point_count,
            index_grid,
            kinds: landforms.kinds.clone(),
            lines,
        };
        let mut described = description.encode()?;
        let described_len = description_len_with_pieces(pieces.len(), described.len())?;
        self.begin_section(SECTION_NAME, SectionKind::Landforms, described_len)?;
        for piece in &pieces {
            let deflated = DeflatedPiece::new(piece)?;
            self.write_piece(&deflated.deflated, u64::from(deflated.inflated_len))?;
            deflated.encode_lengths(&mut described);
        }
        self.end_section(described)
    }
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The landforms the file holds, none where it holds none, refusing a section of that
    /// name that is no landforms, landforms that are not what their description counts, and
    /// landforms [`Landforms::validate`] refuses.
    pub fn landforms(&mut self) -> io::Result<Option<Landforms>> {
        let Some(entry) = self.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Landforms {
            return Err(not_landforms());
        }
        let (offset, section_len) = (entry.offset(), entry.deflated_len);
        let described = entry.description().to_vec();
        let mut rest = ByteReader(&described);
        let description = Description::decode(&mut rest)?;
        let locations = description.piece_locations(&mut rest, 0, section_len)?;
        let section = self.read_section_bytes(offset, section_len)?;
        let run = &description.lines;
        let kind_count = description.kinds.len();
        let mut lines = Vec::with_capacity(run.count as usize);
        for (piece, location) in locations[..run.piece_count()].iter().enumerate() {
            let bytes = location.inflate(&section)?;
            let decode = |rest: &mut ByteReader<'_>| LandformLine::decode(rest, kind_count);
            lines.extend(decode_piece(&bytes, run.count_in(piece), decode)?);
        }
        let landforms = Landforms {
            kinds: description.kinds,
            lines,
        };
        if landforms.point_count() as u64 != u64::from(description.point_count) {
            return Err(malformed(
                "landforms that are not what their description counts",
            ));
        }
        landforms.validate()?;
        Ok(Some(landforms))
    }
}

/// Reads a planet's landforms by place: the lines near a tile, with only the pieces that hold
/// them inflated.
///
/// It holds the section's index: four bytes a tile, and four for each line listed in one. A
/// line read alone is checked as far as it can be without the others.
pub struct LandformReader<R> {
    from: R,
    description: Description,
    /// Where the pieces of lines lie.
    piece_locations: Vec<PieceLocation>,
    index: TileLists,
}

impl<R: ReadAt> LandformReader<R> {
    /// Opens a planet's landforms, reading its index and no line, none for a planet without a
    /// landforms section.
    pub fn open(from: R) -> io::Result<Option<Self>> {
        let planet = PlanetReader::open(PositionedReader::at_start(&from)?)?;
        let Some(entry) = planet.entry(SECTION_NAME) else {
            return Ok(None);
        };
        if entry.kind != SectionKind::Landforms {
            return Err(not_landforms());
        }
        let mut rest = ByteReader(entry.description());
        let description = Description::decode(&mut rest)?;
        let mut piece_locations =
            description.piece_locations(&mut rest, entry.offset(), entry.deflated_len)?;
        let index_location = piece_locations.pop().expect("a section has its index");
        let index_bytes = index_location.inflate(&from)?;
        let mut index_rest = ByteReader(&index_bytes);
        let tile_count = description.index_grid.sample_count();
        let index = TileLists::decode(&mut index_rest, tile_count, description.lines.count)?;
        if !index_rest.is_empty() {
            return Err(not_an_index());
        }
        Ok(Some(LandformReader {
            from,
            description,
            piece_locations,
            index,
        }))
    }

    pub fn line_count(&self) -> u32 {
        self.description.lines.count
    }

    /// The kinds' names, a line naming one by its place here.
    pub fn kinds(&self) -> &[String] {
        &self.description.kinds
    }

    /// The grid of tiles the lines are listed by.
    pub fn index_grid(&self) -> CubeGrid {
        self.description.index_grid
    }

    /// The numbers of the lines that run in a tile of [`Self::index_grid`] or beside it,
    /// rising. Every line whose curve crosses the tile is among them.
    ///
    /// # Panics
    ///
    /// For a tile off its face.
    pub fn lines_near(&self, face: Face, row: u32, column: u32) -> &[u32] {
        let tile = self.description.index_grid.sample_index(face, row, column);
        self.index.of_tile(tile)
    }

    /// The lines of these numbers, in the order asked, refusing a number past the last.
    pub fn lines(&self, numbers: &[u32]) -> io::Result<Vec<LandformLine>> {
        let run = &self.description.lines;
        let kind_count = self.description.kinds.len();
        let mut pieces: HashMap<usize, Vec<LandformLine>> = HashMap::new();
        numbers
            .iter()
            .map(|&number| {
                if number >= run.count {
                    return Err(malformed("a landform line there is not"));
                }
                let (piece, place) = run.piece_of(number);
                if !pieces.contains_key(&piece) {
                    let bytes = self.piece_locations[piece].inflate(&self.from)?;
                    let decode = |rest: &mut ByteReader<'_>| LandformLine::decode(rest, kind_count);
                    pieces.insert(piece, decode_piece(&bytes, run.count_in(piece), decode)?);
                }
                Ok(pieces[&piece][place].clone())
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::planet::tests::{assert_refused, header};

    /// How far apart a line's points are, in radians round the planet.
    const STEP_RAD: f32 = 0.02;
    const TOP_M: f32 = 900.0;
    const FOOT_M: f32 = 600.0;

    fn point(longitude_rad: f32, latitude_rad: f32) -> LandformPoint {
        LandformPoint {
            direction: [
                longitude_rad.cos() * latitude_rad.cos(),
                longitude_rad.sin() * latitude_rad.cos(),
                latitude_rad.sin(),
            ],
            top_elevation_m: TOP_M,
            foot_elevation_m: FOOT_M,
        }
    }

    /// A long cliff running east from one face across the edge onto the next, a short closed
    /// ring of the second kind round a mesa, and an open line of the second kind.
    fn landforms() -> Landforms {
        let east = (0..120)
            .map(|step| point(0.5 + step as f32 * STEP_RAD, 0.1))
            .collect();
        let ring = (0..6)
            .map(|step| {
                let angle = step as f32 * std::f32::consts::TAU / 6.0;
                point(-1.0 + 0.01 * angle.cos(), 0.4 + 0.01 * angle.sin())
            })
            .collect();
        let short = vec![point(2.0, -0.3), point(2.0, -0.32)];
        Landforms {
            kinds: vec![CLIFF.to_owned(), "terrace edge".to_owned()],
            lines: vec![
                LandformLine {
                    kind: 0,
                    is_closed: false,
                    points: east,
                },
                LandformLine {
                    kind: 1,
                    is_closed: true,
                    points: ring,
                },
                LandformLine {
                    kind: 1,
                    is_closed: false,
                    points: short,
                },
            ],
        }
    }

    fn index_grid() -> CubeGrid {
        CubeGrid::new(16)
    }

    fn file_with(landforms: &Landforms) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer.write_landforms(landforms, index_grid()).unwrap();
        writer.finish().unwrap()
    }

    #[test]
    fn landforms_read_back_as_written_whole_and_line_by_line() {
        let landforms = landforms();
        let file = file_with(&landforms);
        let mut reader = PlanetReader::open(Cursor::new(file.clone())).unwrap();
        assert_eq!(reader.landforms().unwrap(), Some(landforms.clone()));
        let by_place = LandformReader::open(file).unwrap().unwrap();
        assert_eq!(by_place.kinds(), landforms.kinds);
        assert_eq!(by_place.line_count(), landforms.lines.len() as u32);
        assert_eq!(by_place.lines(&[2, 0, 1]).unwrap(), {
            let lines = &landforms.lines;
            vec![lines[2].clone(), lines[0].clone(), lines[1].clone()]
        });
        assert_refused(by_place.lines(&[3]).map(drop));
    }

    #[test]
    fn a_planet_without_landforms_reads_none() {
        let file = PlanetWriter::begin(Vec::new(), &header())
            .unwrap()
            .finish()
            .unwrap();
        let mut reader = PlanetReader::open(Cursor::new(file.clone())).unwrap();
        assert_eq!(reader.landforms().unwrap(), None);
        assert!(LandformReader::open(file).unwrap().is_none());
    }

    #[test]
    fn every_line_is_listed_in_every_tile_its_curve_crosses() {
        const SHARES: u32 = 64;
        let landforms = landforms();
        let reader = LandformReader::open(file_with(&landforms))
            .unwrap()
            .unwrap();
        let grid = reader.index_grid();
        let mut faces_crossed = HashSet::new();
        for (number, line) in landforms.lines.iter().enumerate() {
            let curve = line.curve();
            for segment in 0..curve.segment_count() {
                for step in 0..=SHARES {
                    let place = curve.place_at(segment, f64::from(step) / f64::from(SHARES));
                    let (face, row, column) = grid.sample_containing(place);
                    faces_crossed.insert(face);
                    assert!(
                        reader
                            .lines_near(face, row, column)
                            .contains(&(number as u32)),
                        "line {number} not listed where it runs"
                    );
                }
            }
        }
        assert!(faces_crossed.len() > 2, "no line crosses a face's edge");
    }

    fn refused(change: impl FnOnce(&mut Landforms)) {
        let mut landforms = landforms();
        change(&mut landforms);
        assert_refused(landforms.validate());
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        assert_refused(writer.write_landforms(&landforms, index_grid()));
    }

    #[test]
    fn lines_that_could_not_be_are_refused() {
        refused(|landforms| landforms.lines[2].points.truncate(1));
        refused(|landforms| {
            let first = landforms.lines[0].points[0];
            landforms.lines[0].points.insert(0, first);
        });
        refused(|landforms| landforms.lines[0].points[3].direction[1] = f32::NAN);
        refused(|landforms| landforms.lines[0].points[3].foot_elevation_m = f32::INFINITY);
        refused(|landforms| landforms.lines[0].points[3].top_elevation_m = FOOT_M - 1.0);
        refused(|landforms| landforms.lines[1].kind = 2);
        refused(|landforms| landforms.kinds[1] = CLIFF.to_owned());
        refused(|landforms| landforms.kinds[1] = String::new());
        refused(|landforms| landforms.lines[1].points.truncate(2));
        let mut level = landforms();
        level.lines[0].points[3].top_elevation_m = FOOT_M;
        level.validate().unwrap();
    }

    #[test]
    fn a_kind_is_found_by_its_name() {
        let landforms = landforms();
        assert_eq!(landforms.kind_number(CLIFF), Some(0));
        assert_eq!(landforms.kind_number("terrace edge"), Some(1));
        assert_eq!(landforms.kind_number("dune"), None);
    }

    #[test]
    fn a_section_named_landforms_of_another_kind_is_refused() {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer
            .begin_section(SECTION_NAME, SectionKind::Other(200), 0)
            .unwrap();
        writer.end_section(Vec::new()).unwrap();
        let file = writer.finish().unwrap();
        let mut reader = PlanetReader::open(Cursor::new(file.clone())).unwrap();
        assert_refused(reader.landforms().map(drop));
        assert_refused(LandformReader::open(file).map(drop));
    }
}
