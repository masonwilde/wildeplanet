//! A finished planet as a `.wp` file: a few bytes saying what the file is and the
//! planet's name, seed and radius, then sections each deflated on its own, then a directory
//! saying what each section is and where it lies.
//!
//! The directory comes last, so a writer need not say beforehand what it will write, and a file
//! cut short has none and is refused. A reader inflates only the sections it asks for and passes
//! over any it does not know.

use std::io::{self, Read, Seek, SeekFrom, Write};

use flate2::read::DeflateDecoder;

use crate::bytes::{ByteReader, encode_text, malformed};
use crate::deflate::ParallelDeflater;

/// What a `.wp` file opens with.
pub const MAGIC: [u8; 8] = *b"wplanet\0";

/// The layout this module writes and reads. Version 3 took water out of the ground's strata and
/// gave each cell a sea bit. Version 4 gave each stratum its bed's number.
pub const VERSION: u32 = 4;

/// What a whole `.wp` file ends with, after where its directory starts.
const END: [u8; 8] = *b"wplanend";

/// The bytes after the directory: where it starts as a `u64`, then [`END`].
const TAIL_BYTES: usize = size_of::<u64>() + END.len();

/// The most a directory may inflate to, so a corrupt file cannot ask for more memory than
/// this. Chosen. It bounds how many blocks a planet's ground has, since the directory lists
/// every piece of every block: `GroundLayout::new` says how many.
pub(crate) const MAX_DIRECTORY_BYTES: u64 = 1 << 26;

const WRITING_FAILED: &str = "a planet whose writing failed";

pub(crate) const TOO_MANY_PIECES: &str = "more pieces than a directory can list";

/// The bytes the directory opens with: how many sections it lists, a `u32`.
const SECTION_COUNT_BYTES: usize = size_of::<u32>();

/// The version a `.wp` file says it is, read from its first bytes.
pub fn read_version(mut from: impl Read) -> io::Result<u32> {
    let mut magic = [0; MAGIC.len()];
    from.read_exact(&mut magic)?;
    if magic != MAGIC {
        return Err(malformed("not a wildeplanet file"));
    }
    let mut version = [0; size_of::<u32>()];
    from.read_exact(&mut version)?;
    Ok(u32::from_le_bytes(version))
}

/// What a planet is before any of its sections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    /// The seed the planet was generated from.
    pub seed: u32,
    pub radius_m: u32,
}

impl Header {
    /// The header of a file whose version has been read and is [`VERSION`].
    fn read(from: &mut impl Read) -> io::Result<Header> {
        let mut name_len = [0; size_of::<u16>()];
        from.read_exact(&mut name_len)?;
        let name = read_to_vec_of_len(from, u64::from(u16::from_le_bytes(name_len)))?;
        let name = String::from_utf8(name).map_err(|_| malformed("the name is not text"))?;
        let mut numbers = [0; 2 * size_of::<u32>()];
        from.read_exact(&mut numbers)?;
        let mut numbers = ByteReader(&numbers);
        Ok(Header {
            name,
            seed: numbers.u32()?,
            radius_m: numbers.u32()?,
        })
    }
}

/// What a section holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Field,
    /// The planet's ground in blocks, each piece of a block deflated on its own.
    Ground,
    /// How the planet turns and goes round its star, all of it in the section's description.
    Orbit,
    /// Where the planet's water runs and stands, as lines over the sphere.
    Water,
    /// Lines over the sphere where the ground does what its cells cannot say: a cliff, a
    /// ridge, a valley floor.
    Landforms,
    /// Places on the sphere the ground's cells round off: a summit, a pass.
    PointLandforms,
    /// A kind added since this reader was written, by its number.
    Other(u8),
}

impl SectionKind {
    const FIELD_CODE: u8 = 1;
    const GROUND_CODE: u8 = 2;
    const ORBIT_CODE: u8 = 3;
    const WATER_CODE: u8 = 4;
    const LANDFORMS_CODE: u8 = 5;
    const POINT_LANDFORMS_CODE: u8 = 6;

    fn code(self) -> u8 {
        match self {
            SectionKind::Field => Self::FIELD_CODE,
            SectionKind::Ground => Self::GROUND_CODE,
            SectionKind::Orbit => Self::ORBIT_CODE,
            SectionKind::Water => Self::WATER_CODE,
            SectionKind::Landforms => Self::LANDFORMS_CODE,
            SectionKind::PointLandforms => Self::POINT_LANDFORMS_CODE,
            SectionKind::Other(code) => code,
        }
    }

    fn from_code(code: u8) -> SectionKind {
        match code {
            Self::FIELD_CODE => SectionKind::Field,
            Self::GROUND_CODE => SectionKind::Ground,
            Self::ORBIT_CODE => SectionKind::Orbit,
            Self::WATER_CODE => SectionKind::Water,
            Self::LANDFORMS_CODE => SectionKind::Landforms,
            Self::POINT_LANDFORMS_CODE => SectionKind::PointLandforms,
            other => SectionKind::Other(other),
        }
    }
}

/// One section as the directory lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    pub kind: SectionKind,
    /// How many bytes the section inflates to.
    pub inflated_len: u64,
    /// How many bytes it takes in the file.
    pub deflated_len: u64,
    offset: u64,
    /// What a reader of this kind needs to read the section, in the kind's own layout.
    description: Vec<u8>,
}

impl DirectoryEntry {
    /// Where the section starts in the file.
    pub(crate) fn offset(&self) -> u64 {
        self.offset
    }

    pub(crate) fn description(&self) -> &[u8] {
        &self.description
    }

    /// How many bytes the directory takes for a section of this name and a description this
    /// long: the name as text, the kind, where it lies and its two lengths, then the
    /// description behind its own length.
    fn encoded_len(name: &str, description_len: usize) -> usize {
        size_of::<u16>()
            + name.len()
            + size_of::<u8>()
            + 3 * size_of::<u64>()
            + size_of::<u32>()
            + description_len
    }
}

/// A writer that counts what passes through it.
struct CountingWriter<W: Write> {
    inner: W,
    written: u64,
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.written += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

enum WriterState<W: Write> {
    BetweenSections(CountingWriter<W>),
    InSection {
        to: CountingWriter<W>,
        entry: DirectoryEntry,
        /// How long the description the section was opened for is.
        description_len: usize,
    },
    /// A write failed partway, and the file is not to be trusted.
    Failed,
}

/// A `.wp` file written a section at a time, in any order, each a piece at a time. The ground
/// is opened by `begin_ground` and a field by `begin_field` or `write_field`.
pub struct PlanetWriter<W: Write> {
    state: WriterState<W>,
    entries: Vec<DirectoryEntry>,
    /// How many bytes the directory will take for every section begun so far.
    directory_len: usize,
}

impl<W: Write> PlanetWriter<W> {
    pub fn begin(to: W, header: &Header) -> io::Result<Self> {
        let mut to = CountingWriter {
            inner: to,
            written: 0,
        };
        let mut opening = MAGIC.to_vec();
        opening.extend_from_slice(&VERSION.to_le_bytes());
        encode_text(&mut opening, &header.name)?;
        opening.extend_from_slice(&header.seed.to_le_bytes());
        opening.extend_from_slice(&header.radius_m.to_le_bytes());
        to.write_all(&opening)?;
        Ok(Self {
            state: WriterState::BetweenSections(to),
            entries: Vec::new(),
            directory_len: SECTION_COUNT_BYTES,
        })
    }

    /// Opens a section, to be written as pieces each deflated on its own and closed with a
    /// description this long, refusing a name already written and a section whose description
    /// would make the directory, with every section before it, longer than a reader will read.
    pub(crate) fn begin_section(
        &mut self,
        name: &str,
        kind: SectionKind,
        description_len: usize,
    ) -> io::Result<()> {
        if matches!(self.state, WriterState::Failed) {
            return Err(malformed(WRITING_FAILED));
        }
        if self.entries.iter().any(|entry| entry.name == name) {
            return Err(malformed("a second section of one name"));
        }
        let directory_len = self
            .directory_len
            .checked_add(DirectoryEntry::encoded_len(name, description_len))
            .filter(|&len| len as u64 <= MAX_DIRECTORY_BYTES)
            .ok_or_else(|| malformed(TOO_MANY_PIECES))?;
        match std::mem::replace(&mut self.state, WriterState::Failed) {
            WriterState::BetweenSections(to) => {
                self.directory_len = directory_len;
                let entry = DirectoryEntry {
                    name: name.to_owned(),
                    kind,
                    inflated_len: 0,
                    deflated_len: 0,
                    offset: to.written,
                    description: Vec::new(),
                };
                self.state = WriterState::InSection {
                    to,
                    entry,
                    description_len,
                };
                Ok(())
            }
            state @ WriterState::InSection { .. } => {
                self.state = state;
                Err(malformed("a section opened inside another"))
            }
            WriterState::Failed => Err(malformed(WRITING_FAILED)),
        }
    }

    /// The next piece of the section under way, already deflated, and how many bytes it
    /// inflates to.
    pub(crate) fn write_piece(&mut self, deflated: &[u8], inflated_len: u64) -> io::Result<()> {
        let (to, entry) = match &mut self.state {
            WriterState::InSection { to, entry, .. } => (to, entry),
            WriterState::Failed => return Err(malformed(WRITING_FAILED)),
            _ => return Err(malformed("no section is under way")),
        };
        entry.inflated_len += inflated_len;
        let written = to.write_all(deflated);
        if written.is_err() {
            self.state = WriterState::Failed;
        }
        written
    }

    /// Closes the section under way with what a reader needs to find and read its pieces,
    /// refusing a description of another length than the section was opened for, which leaves
    /// the writer failed.
    pub(crate) fn end_section(&mut self, description: Vec<u8>) -> io::Result<()> {
        match std::mem::replace(&mut self.state, WriterState::Failed) {
            WriterState::InSection {
                description_len, ..
            } if description_len != description.len() => Err(malformed(
                "a section's description is not as long as it was opened for",
            )),
            WriterState::InSection { to, mut entry, .. } => {
                entry.deflated_len = to.written - entry.offset;
                entry.description = description;
                self.entries.push(entry);
                self.state = WriterState::BetweenSections(to);
                Ok(())
            }
            WriterState::Failed => Err(malformed(WRITING_FAILED)),
            state => {
                self.state = state;
                Err(malformed("no section is under way"))
            }
        }
    }

    /// Writes the directory and closes the file, handing back what it was written into.
    pub fn finish(self) -> io::Result<W> {
        let to = match self.state {
            WriterState::BetweenSections(to) => to,
            WriterState::Failed => return Err(malformed(WRITING_FAILED)),
            _ => return Err(malformed("a planet finished with a section open")),
        };
        let directory_offset = to.written;
        let mut directory = ParallelDeflater::new(to);
        directory.write_all(&encode_directory(&self.entries)?)?;
        let mut to = directory.finish()?.inner;
        to.write_all(&directory_offset.to_le_bytes())?;
        to.write_all(&END)?;
        to.flush()?;
        Ok(to)
    }
}

fn encode_directory(entries: &[DirectoryEntry]) -> io::Result<Vec<u8>> {
    let count = u32::try_from(entries.len()).map_err(|_| malformed("too many sections"))?;
    let mut bytes = count.to_le_bytes().to_vec();
    for entry in entries {
        encode_text(&mut bytes, &entry.name)?;
        bytes.push(entry.kind.code());
        for number in [entry.offset, entry.deflated_len, entry.inflated_len] {
            bytes.extend_from_slice(&number.to_le_bytes());
        }
        let description_len = u32::try_from(entry.description.len())
            .map_err(|_| malformed("a section's description too long"))?;
        bytes.extend_from_slice(&description_len.to_le_bytes());
        bytes.extend_from_slice(&entry.description);
    }
    if bytes.len() as u64 > MAX_DIRECTORY_BYTES {
        return Err(malformed("a directory longer than a reader will read"));
    }
    Ok(bytes)
}

fn decode_directory(bytes: &[u8], sections_end: u64) -> io::Result<Vec<DirectoryEntry>> {
    let mut rest = ByteReader(bytes);
    let mut entries: Vec<DirectoryEntry> = Vec::new();
    for _ in 0..rest.u32()? {
        let name = rest.text()?;
        let kind = SectionKind::from_code(rest.u8()?);
        let (offset, deflated_len, inflated_len) = (rest.u64()?, rest.u64()?, rest.u64()?);
        let description_len = rest.u32()? as usize;
        let description = rest.bytes(description_len)?.to_vec();
        if offset
            .checked_add(deflated_len)
            .is_none_or(|end| end > sections_end)
        {
            return Err(malformed("a section lies outside the file"));
        }
        if entries.iter().any(|entry| entry.name == name) {
            return Err(malformed("a second section of one name"));
        }
        entries.push(DirectoryEntry {
            name,
            kind,
            inflated_len,
            deflated_len,
            offset,
            description,
        });
    }
    if !rest.is_empty() {
        return Err(malformed(
            "the directory holds more than the sections it counts",
        ));
    }
    Ok(entries)
}

/// The directory of a file whose header ends at `header_end`.
fn read_directory(
    from: &mut (impl Read + Seek),
    header_end: u64,
) -> io::Result<Vec<DirectoryEntry>> {
    let cut_short = || malformed("a planet cut short");
    let len = from.seek(SeekFrom::End(0))?;
    let tail_offset = len
        .checked_sub(TAIL_BYTES as u64)
        .filter(|&offset| offset >= header_end)
        .ok_or_else(cut_short)?;
    from.seek(SeekFrom::Start(tail_offset))?;
    let mut tail = [0; TAIL_BYTES];
    from.read_exact(&mut tail)?;
    let mut tail = ByteReader(&tail);
    let directory_offset = tail.u64()?;
    if tail.array()? != END || directory_offset < header_end || directory_offset > tail_offset {
        return Err(cut_short());
    }
    from.seek(SeekFrom::Start(directory_offset))?;
    let mut directory = Vec::new();
    let mut inflated = DeflateDecoder::new(from.take(tail_offset - directory_offset))
        .take(MAX_DIRECTORY_BYTES + 1);
    inflated.read_to_end(&mut directory)?;
    if directory.len() as u64 > MAX_DIRECTORY_BYTES {
        return Err(malformed("a directory longer than a reader will read"));
    }
    decode_directory(&directory, directory_offset)
}

/// A `.wp` file open for reading: its header and directory, and its sections on asking.
pub struct PlanetReader<R> {
    from: R,
    pub header: Header,
    entries: Vec<DirectoryEntry>,
}

impl<R: Read + Seek> PlanetReader<R> {
    /// Opens a planet, reading its header and its directory and none of its sections.
    pub fn open(mut from: R) -> io::Result<Self> {
        from.seek(SeekFrom::Start(0))?;
        if read_version(&mut from)? != VERSION {
            return Err(malformed(
                "a version of the planet file this reader does not read",
            ));
        }
        let header = Header::read(&mut from)?;
        let header_end = from.stream_position()?;
        let entries = read_directory(&mut from, header_end)?;
        Ok(Self {
            from,
            header,
            entries,
        })
    }

    /// Every section the file holds, in the order written.
    pub fn entries(&self) -> &[DirectoryEntry] {
        &self.entries
    }

    pub fn entry(&self, name: &str) -> Option<&DirectoryEntry> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// A section's bytes as the file holds them, its pieces still deflated.
    pub(crate) fn read_section_bytes(&mut self, offset: u64, len: u64) -> io::Result<Vec<u8>> {
        self.from.seek(SeekFrom::Start(offset))?;
        read_to_vec_of_len(&mut self.from, len)
    }
}

/// Reads `len` bytes, growing the buffer only as the bytes arrive, so a corrupt length cannot
/// ask for more memory than the file holds.
fn read_to_vec_of_len(from: &mut impl Read, len: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    from.take(len).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != len {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use super::*;

    pub(crate) fn header() -> Header {
        Header {
            name: "Tellus".to_owned(),
            seed: 7,
            radius_m: 1_024_000,
        }
    }

    pub(crate) fn assert_refused<T>(result: io::Result<T>) {
        assert_eq!(
            result.err().map(|error| error.kind()),
            Some(io::ErrorKind::InvalidData)
        );
    }

    const UNKNOWN_KIND: SectionKind = SectionKind::Other(200);

    /// Writes a section of one piece, these bytes as they are, described by these bytes.
    fn write_section(
        writer: &mut PlanetWriter<Vec<u8>>,
        name: &str,
        piece: &[u8],
        description: &[u8],
    ) -> io::Result<()> {
        writer.begin_section(name, UNKNOWN_KIND, description.len())?;
        writer.write_piece(piece, piece.len() as u64)?;
        writer.end_section(description.to_vec())
    }

    fn file_of_sections(sections: &[&str]) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        for name in sections {
            write_section(&mut writer, name, name.as_bytes(), &[1, 2, 3]).unwrap();
        }
        writer.finish().unwrap()
    }

    /// A writer whose every write fails once it has taken `room` bytes.
    struct FailingWriter {
        room: usize,
    }

    impl Write for FailingWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if bytes.len() > self.room {
                return Err(io::ErrorKind::StorageFull.into());
            }
            self.room -= bytes.len();
            Ok(bytes.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_planet_of_several_sections_lists_them_as_written_and_hands_each_its_bytes() {
        let names = ["elevation", "temperature", "biome"];
        let mut planet = PlanetReader::open(Cursor::new(file_of_sections(&names))).unwrap();
        assert_eq!(planet.header, header());
        assert_eq!(
            planet
                .entries()
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            names
        );
        for name in names {
            let entry = planet.entry(name).unwrap().clone();
            assert_eq!(entry.kind, UNKNOWN_KIND);
            assert_eq!(entry.description(), [1, 2, 3]);
            assert_eq!(entry.inflated_len, name.len() as u64);
            let bytes = planet
                .read_section_bytes(entry.offset(), entry.deflated_len)
                .unwrap();
            assert_eq!(bytes, name.as_bytes());
        }
        assert!(planet.entry("rain").is_none());
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused() {
        let bytes = file_of_sections(&["elevation", "biome"]);
        for len in 0..bytes.len() {
            assert!(
                PlanetReader::open(Cursor::new(&bytes[..len])).is_err(),
                "cut to {len} bytes"
            );
        }
    }

    #[test]
    fn a_second_section_of_one_name_is_refused() {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        write_section(&mut writer, "elevation", &[0], &[]).unwrap();
        assert_refused(write_section(&mut writer, "elevation", &[0], &[]));
        write_section(&mut writer, "biome", &[0], &[]).unwrap();
    }

    #[test]
    fn a_section_of_a_kind_the_reader_does_not_know_is_listed_by_its_number() {
        let planet = PlanetReader::open(Cursor::new(file_of_sections(&["winds"]))).unwrap();
        assert_eq!(
            planet.entry("winds").map(|entry| entry.kind),
            Some(UNKNOWN_KIND)
        );
        for kind in [
            SectionKind::Field,
            SectionKind::Ground,
            SectionKind::Orbit,
            SectionKind::Water,
            SectionKind::Landforms,
            SectionKind::PointLandforms,
            UNKNOWN_KIND,
        ] {
            assert_eq!(SectionKind::from_code(kind.code()), kind);
        }
    }

    #[test]
    fn a_writer_refuses_a_section_inside_another_a_piece_outside_one_and_an_open_file() {
        let begin = || PlanetWriter::begin(Vec::new(), &header()).unwrap();

        let mut inside = begin();
        inside.begin_section("elevation", UNKNOWN_KIND, 0).unwrap();
        assert_refused(inside.begin_section("biome", UNKNOWN_KIND, 0));
        assert_refused(inside.finish());

        assert_refused(begin().write_piece(&[0], 1));
        assert_refused(begin().end_section(Vec::new()));
    }

    #[test]
    fn a_writer_whose_write_failed_says_so_at_every_later_call() {
        let opening_len = PlanetWriter::begin(Vec::new(), &header())
            .unwrap()
            .finish()
            .unwrap()
            .len();
        let mut writer = PlanetWriter::begin(
            FailingWriter {
                room: opening_len + 1,
            },
            &header(),
        )
        .unwrap();
        writer.begin_section("elevation", UNKNOWN_KIND, 0).unwrap();
        writer.write_piece(&[0], 1).unwrap();
        writer.end_section(Vec::new()).unwrap();
        writer
            .begin_section("ground", SectionKind::Ground, 0)
            .unwrap();
        assert_eq!(
            writer
                .write_piece(&[0; 4096], 0)
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::StorageFull)
        );
        let failed = |result: io::Result<()>| result.unwrap_err().to_string();
        assert_eq!(failed(writer.write_piece(&[0], 0)), WRITING_FAILED);
        assert_eq!(failed(writer.end_section(Vec::new())), WRITING_FAILED);
        for name in ["biome", "elevation"] {
            assert_eq!(
                failed(writer.begin_section(name, UNKNOWN_KIND, 0)),
                WRITING_FAILED,
                "{name}"
            );
        }
        assert_eq!(failed(writer.finish().map(|_| ())), WRITING_FAILED);
    }

    #[test]
    fn a_section_that_would_overfill_the_directory_with_those_before_it_is_refused_when_begun() {
        let description_len = MAX_DIRECTORY_BYTES as usize / 2 + 1;
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        write_section(&mut writer, "ground", &[0], &vec![0; description_len]).unwrap();
        let refused = writer.begin_section("biome", UNKNOWN_KIND, description_len);
        assert_eq!(refused.unwrap_err().to_string(), TOO_MANY_PIECES);
        write_section(&mut writer, "biome", &[0], &[]).unwrap();
        let file = writer.finish().unwrap();
        assert!(PlanetReader::open(Cursor::new(file)).is_ok());
    }

    #[test]
    fn the_directory_is_as_long_as_the_writer_counted_it() {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        for (name, description) in [("elevation", vec![]), ("temperature", vec![7; 300])] {
            write_section(&mut writer, name, &[0], &description).unwrap();
        }
        assert_eq!(
            encode_directory(&writer.entries).unwrap().len(),
            writer.directory_len
        );
    }

    #[test]
    fn a_section_closed_with_a_description_of_another_length_fails_the_writer() {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer.begin_section("elevation", UNKNOWN_KIND, 2).unwrap();
        assert_refused(writer.end_section(vec![0; 3]));
        assert_eq!(writer.finish().unwrap_err().to_string(), WRITING_FAILED);
    }

    #[test]
    fn a_file_that_is_not_a_planet_or_is_of_another_version_is_refused() {
        let mut other = file_of_sections(&["biome"]);
        other[0] = b'x';
        assert_refused(PlanetReader::open(Cursor::new(other)));
        for version in [VERSION - 1, VERSION + 1] {
            let mut bytes = file_of_sections(&["biome"]);
            bytes[MAGIC.len()..MAGIC.len() + size_of::<u32>()]
                .copy_from_slice(&u32::to_le_bytes(version));
            assert_refused(PlanetReader::open(Cursor::new(bytes)));
        }
    }
}
