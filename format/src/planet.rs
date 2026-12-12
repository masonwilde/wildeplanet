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
use crate::field::{Field, FieldDescription, Values};

/// What a `.wp` file opens with.
pub const MAGIC: [u8; 8] = *b"wplanet\0";

/// The layout this module writes and reads.
pub const VERSION: u32 = 2;

/// What a whole `.wp` file ends with, after where its directory starts.
const END: [u8; 8] = *b"wplanend";

/// The bytes after the directory: where it starts as a `u64`, then [`END`].
const TAIL_BYTES: usize = size_of::<u64>() + END.len();

/// The most a directory may inflate to, so a corrupt file cannot ask for more memory than
/// this. Chosen. It bounds how many blocks a planet's ground has, since the directory lists
/// every piece of every block: `GroundLayout::new` says how many.
pub(crate) const MAX_DIRECTORY_BYTES: u64 = 1 << 26;

const WRITING_FAILED: &str = "a planet whose writing failed";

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
    /// A kind added since this reader was written, by its number.
    Other(u8),
}

impl SectionKind {
    const FIELD_CODE: u8 = 1;
    const GROUND_CODE: u8 = 2;

    fn code(self) -> u8 {
        match self {
            SectionKind::Field => Self::FIELD_CODE,
            SectionKind::Ground => Self::GROUND_CODE,
            SectionKind::Other(code) => code,
        }
    }

    fn from_code(code: u8) -> SectionKind {
        match code {
            Self::FIELD_CODE => SectionKind::Field,
            Self::GROUND_CODE => SectionKind::Ground,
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
        body: ParallelDeflater<CountingWriter<W>>,
        entry: DirectoryEntry,
        bytes_wanted: u64,
    },
    InPieces {
        to: CountingWriter<W>,
        entry: DirectoryEntry,
    },
    /// A write failed partway, and the file is not to be trusted.
    Failed,
}

/// A `.wp` file written a section at a time, in any order, each whole or in pieces.
pub struct PlanetWriter<W: Write> {
    state: WriterState<W>,
    entries: Vec<DirectoryEntry>,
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
        })
    }

    /// Writes a field whole.
    pub fn write_field(&mut self, field: &Field) -> io::Result<()> {
        self.begin_field(field.description())?;
        self.write_field_bytes(&field.values().encode())?;
        self.end_field()
    }

    /// Opens a field to be written a run of bytes at a time: its stored numbers, little-endian,
    /// layer after layer in grid order.
    pub fn begin_field(&mut self, description: &FieldDescription) -> io::Result<()> {
        let inflated_len = description
            .inflated_len()
            .ok_or_else(|| malformed("a field too large to store"))?;
        self.begin_section(
            &description.name,
            SectionKind::Field,
            description.encode()?,
            inflated_len,
        )
    }

    /// The next bytes of the field under way, refusing more than its description says it holds.
    pub fn write_field_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write_section_bytes(bytes)
    }

    /// Closes the field under way, refusing one short of the bytes its description says.
    pub fn end_field(&mut self) -> io::Result<()> {
        self.end_section()
    }

    /// Opens a section that will hold `inflated_len` bytes, refusing a name already written.
    pub(crate) fn begin_section(
        &mut self,
        name: &str,
        kind: SectionKind,
        description: Vec<u8>,
        inflated_len: u64,
    ) -> io::Result<()> {
        self.open_section(name, kind, description, inflated_len, |to, entry| {
            WriterState::InSection {
                body: ParallelDeflater::new(to),
                entry,
                bytes_wanted: inflated_len,
            }
        })
    }

    /// Opens a section made of pieces each deflated on its own, refusing a name already written.
    pub(crate) fn begin_pieces(&mut self, name: &str, kind: SectionKind) -> io::Result<()> {
        self.open_section(name, kind, Vec::new(), 0, |to, entry| {
            WriterState::InPieces { to, entry }
        })
    }

    fn open_section(
        &mut self,
        name: &str,
        kind: SectionKind,
        description: Vec<u8>,
        inflated_len: u64,
        opened: impl FnOnce(CountingWriter<W>, DirectoryEntry) -> WriterState<W>,
    ) -> io::Result<()> {
        if self.entries.iter().any(|entry| entry.name == name) {
            return Err(malformed("a second section of one name"));
        }
        match std::mem::replace(&mut self.state, WriterState::Failed) {
            WriterState::BetweenSections(to) => {
                let entry = DirectoryEntry {
                    name: name.to_owned(),
                    kind,
                    inflated_len,
                    deflated_len: 0,
                    offset: to.written,
                    description,
                };
                self.state = opened(to, entry);
                Ok(())
            }
            state @ (WriterState::InSection { .. } | WriterState::InPieces { .. }) => {
                self.state = state;
                Err(malformed("a section opened inside another"))
            }
            WriterState::Failed => Err(malformed(WRITING_FAILED)),
        }
    }

    /// The next piece of the section of pieces under way, already deflated, and how many bytes
    /// it inflates to.
    pub(crate) fn write_piece(&mut self, deflated: &[u8], inflated_len: u64) -> io::Result<()> {
        let (to, entry) = match &mut self.state {
            WriterState::InPieces { to, entry } => (to, entry),
            WriterState::Failed => return Err(malformed(WRITING_FAILED)),
            _ => return Err(malformed("no section of pieces is under way")),
        };
        entry.inflated_len += inflated_len;
        let written = to.write_all(deflated);
        if written.is_err() {
            self.state = WriterState::Failed;
        }
        written
    }

    /// Closes the section of pieces under way with what a reader needs to find and read them.
    pub(crate) fn end_pieces(&mut self, description: Vec<u8>) -> io::Result<()> {
        match std::mem::replace(&mut self.state, WriterState::Failed) {
            WriterState::InPieces { to, mut entry } => {
                entry.deflated_len = to.written - entry.offset;
                entry.description = description;
                self.entries.push(entry);
                self.state = WriterState::BetweenSections(to);
                Ok(())
            }
            WriterState::Failed => Err(malformed(WRITING_FAILED)),
            state => {
                self.state = state;
                Err(malformed("no section of pieces is under way"))
            }
        }
    }

    /// The next bytes of the section under way, refusing more than it said it would hold.
    pub(crate) fn write_section_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        let (body, bytes_wanted) = match &mut self.state {
            WriterState::InSection {
                body, bytes_wanted, ..
            } => (body, bytes_wanted),
            WriterState::Failed => return Err(malformed(WRITING_FAILED)),
            _ => return Err(malformed("no section is under way")),
        };
        let len = bytes.len() as u64;
        if len > *bytes_wanted {
            return Err(malformed("a section filled past its end"));
        }
        *bytes_wanted -= len;
        let written = body.write_all(bytes);
        if written.is_err() {
            self.state = WriterState::Failed;
        }
        written
    }

    /// Closes the section under way, refusing one short of what it said it would hold.
    pub(crate) fn end_section(&mut self) -> io::Result<()> {
        match std::mem::replace(&mut self.state, WriterState::Failed) {
            WriterState::InSection {
                body,
                mut entry,
                bytes_wanted: 0,
            } => {
                let to = body.finish()?;
                entry.deflated_len = to.written - entry.offset;
                self.entries.push(entry);
                self.state = WriterState::BetweenSections(to);
                Ok(())
            }
            state @ WriterState::InSection { .. } => {
                self.state = state;
                Err(malformed(
                    "a section closed short of what it said it would hold",
                ))
            }
            state @ (WriterState::BetweenSections(_) | WriterState::InPieces { .. }) => {
                self.state = state;
                Err(malformed("no section is under way"))
            }
            WriterState::Failed => Err(malformed(WRITING_FAILED)),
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

    /// The field of this name, none where the file holds no field so named.
    pub fn read_field(&mut self, name: &str) -> io::Result<Option<Field>> {
        let Some(description) = self.field_description(name)? else {
            return Ok(None);
        };
        let entry = self.entry(name).expect("a described field has an entry");
        if description.inflated_len() != Some(entry.inflated_len) {
            return Err(malformed("a field does not fill the grid it names"));
        }
        let (offset, deflated_len, inflated_len) =
            (entry.offset, entry.deflated_len, entry.inflated_len);
        self.from.seek(SeekFrom::Start(offset))?;
        let deflated = (&mut self.from).take(deflated_len);
        let bytes = read_to_vec_of_len(&mut DeflateDecoder::new(deflated), inflated_len)?;
        let values = Values::decode(description.stored_type, &bytes);
        Field::new(description, values).map(Some)
    }

    /// What the directory says of a field without inflating it, none where there is no such field.
    pub fn field_description(&self, name: &str) -> io::Result<Option<FieldDescription>> {
        self.entry(name)
            .filter(|entry| entry.kind == SectionKind::Field)
            .map(|entry| FieldDescription::decode(name, &entry.description))
            .transpose()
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
    use crate::cube::CubeGrid;
    use crate::field::{LayerNames, StoredType};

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

    const MONTHS: u32 = 12;

    fn elevation() -> Field {
        let grid = CubeGrid::new(8);
        let description = FieldDescription {
            unit: "m".to_owned(),
            ..FieldDescription::plain("elevation", grid, StoredType::I16)
        };
        Field::new(
            description,
            Values::I16(
                (0..grid.sample_count())
                    .map(|sample| sample as i16 * 37 - 3000)
                    .collect(),
            ),
        )
        .unwrap()
    }

    fn temperature() -> Field {
        let grid = CubeGrid::new(4);
        let description = FieldDescription {
            layer_count: MONTHS,
            scale: 0.1,
            no_data: Some(f64::from(i16::MIN)),
            unit: "°C".to_owned(),
            layer_names: LayerNames::Year {
                first_start_year_fraction: 0.0277,
            },
            ..FieldDescription::plain("temperature", grid, StoredType::I16)
        };
        let values = (0..description.value_count())
            .map(|index| index as i16 - 400)
            .collect();
        Field::new(description, Values::I16(values)).unwrap()
    }

    fn biome() -> Field {
        let grid = CubeGrid::new(2);
        let description = FieldDescription {
            category_names: vec!["forest".to_owned(), "tundra".to_owned()],
            ..FieldDescription::plain("biome", grid, StoredType::U8)
        };
        Field::new(
            description,
            Values::U8(
                (0..grid.sample_count())
                    .map(|index| (index % 3) as u8)
                    .collect(),
            ),
        )
        .unwrap()
    }

    fn written(fields: &[Field]) -> Vec<u8> {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        for field in fields {
            writer.write_field(field).unwrap();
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
    fn a_planet_of_several_fields_reads_back_the_same() {
        let fields = [elevation(), temperature(), biome()];
        let mut planet = PlanetReader::open(Cursor::new(written(&fields))).unwrap();
        assert_eq!(planet.header, header());
        assert_eq!(
            planet
                .entries()
                .iter()
                .map(|entry| entry.name.as_str())
                .collect::<Vec<_>>(),
            ["elevation", "temperature", "biome"]
        );
        for field in &fields {
            assert_eq!(
                planet
                    .read_field(&field.description().name)
                    .unwrap()
                    .as_ref(),
                Some(field)
            );
        }
        assert_eq!(planet.read_field("rain").unwrap(), None);
    }

    #[test]
    fn a_field_is_read_with_the_bytes_of_every_other_section_spoiled() {
        let fields = [elevation(), temperature(), biome()];
        let mut bytes = written(&fields);
        let planet = PlanetReader::open(Cursor::new(bytes.clone())).unwrap();
        for other in ["elevation", "biome"] {
            let entry = planet.entry(other).unwrap();
            bytes[entry.offset as usize..(entry.offset + entry.deflated_len) as usize].fill(0xff);
        }
        let mut spoiled = PlanetReader::open(Cursor::new(bytes)).unwrap();
        assert_eq!(
            spoiled.read_field("temperature").unwrap(),
            Some(temperature())
        );
        assert!(spoiled.read_field("elevation").is_err());
    }

    #[test]
    fn a_field_is_described_without_being_inflated() {
        let planet = PlanetReader::open(Cursor::new(written(&[temperature()]))).unwrap();
        assert_eq!(
            planet.field_description("temperature").unwrap(),
            Some(temperature().description().clone())
        );
        assert_eq!(planet.field_description("rain").unwrap(), None);
    }

    #[test]
    fn a_value_is_its_stored_number_scaled_and_no_data_is_none() {
        let description = temperature().description().clone();
        let samples_per_layer = description.grid.sample_count();
        let last_layer = MONTHS as usize - 1;
        let mut values = vec![0i16; description.value_count()];
        values[5] = -123;
        values[6] = i16::MIN;
        values[last_layer * samples_per_layer + 5] = 77;
        let field = Field::new(description, Values::I16(values)).unwrap();
        assert_eq!(field.value(0, 5), Some(-12.3));
        assert_eq!(field.value(0, 6), None);
        assert_eq!(field.value(last_layer, 5), Some(7.7));
        assert_eq!(field.value(last_layer, 6), Some(0.0));
    }

    #[test]
    fn a_value_is_asked_only_of_a_sample_and_a_layer_the_field_has() {
        let field = temperature();
        let samples_per_layer = field.description().grid.sample_count();
        let past_the_layer = std::panic::catch_unwind(|| field.value(0, samples_per_layer));
        assert!(
            past_the_layer.is_err(),
            "the next layer's value was handed back"
        );
        assert!(std::panic::catch_unwind(|| field.value(MONTHS as usize, 0)).is_err());
    }

    #[test]
    fn a_file_cut_short_anywhere_is_refused() {
        let bytes = written(&[elevation(), biome()]);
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
        writer.write_field(&elevation()).unwrap();
        assert_refused(writer.write_field(&elevation()));
    }

    #[test]
    fn a_section_of_a_kind_the_reader_does_not_know_is_listed_and_passed_over() {
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer
            .begin_section("winds", SectionKind::Other(200), vec![1, 2, 3], 5)
            .unwrap();
        writer.write_section_bytes(&[9; 5]).unwrap();
        writer.end_section().unwrap();
        writer.write_field(&elevation()).unwrap();
        let mut planet = PlanetReader::open(Cursor::new(writer.finish().unwrap())).unwrap();
        assert_eq!(
            planet.entry("winds").map(|entry| entry.kind),
            Some(SectionKind::Other(200))
        );
        assert_eq!(planet.read_field("winds").unwrap(), None);
        assert_eq!(planet.read_field("elevation").unwrap(), Some(elevation()));
    }

    #[test]
    fn a_field_written_in_pieces_is_the_file_written_whole() {
        let field = temperature();
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        writer.begin_field(field.description()).unwrap();
        for piece in field.values().encode().chunks(11) {
            writer.write_field_bytes(piece).unwrap();
        }
        writer.end_field().unwrap();
        assert_eq!(writer.finish().unwrap(), written(&[field]));
    }

    #[test]
    fn a_writer_refuses_a_section_short_past_its_end_or_inside_another() {
        let begin = || PlanetWriter::begin(Vec::new(), &header()).unwrap();
        let description = elevation().description().clone();

        let mut short = begin();
        short.begin_field(&description).unwrap();
        short.write_section_bytes(&[0; 10]).unwrap();
        assert_refused(short.end_section());
        assert_refused(short.finish());

        let mut long = begin();
        long.begin_field(&biome().description().clone()).unwrap();
        assert_refused(long.write_section_bytes(&[0; 25]));

        let mut inside = begin();
        inside.begin_field(&description).unwrap();
        assert_refused(inside.begin_field(&biome().description().clone()));

        assert_refused(begin().write_section_bytes(&[0]));
        assert_refused(begin().end_section());
    }

    #[test]
    fn a_writer_whose_write_failed_says_so_at_every_later_call() {
        let opening_len = PlanetWriter::begin(Vec::new(), &header())
            .unwrap()
            .finish()
            .unwrap()
            .len();
        let mut writer =
            PlanetWriter::begin(FailingWriter { room: opening_len }, &header()).unwrap();
        writer.begin_pieces("ground", SectionKind::Ground).unwrap();
        assert_eq!(
            writer
                .write_piece(&[0; 4096], 0)
                .err()
                .map(|error| error.kind()),
            Some(io::ErrorKind::StorageFull)
        );
        let failed = |result: io::Result<()>| result.unwrap_err().to_string();
        assert_eq!(failed(writer.write_piece(&[0], 0)), WRITING_FAILED);
        assert_eq!(failed(writer.end_pieces(Vec::new())), WRITING_FAILED);
        assert_eq!(failed(writer.finish().map(|_| ())), WRITING_FAILED);

        let description = elevation().description().clone();
        let mut writer =
            PlanetWriter::begin(FailingWriter { room: opening_len }, &header()).unwrap();
        writer.begin_field(&description).unwrap();
        writer
            .write_field_bytes(&elevation().values().encode())
            .unwrap();
        assert_eq!(
            writer.end_field().err().map(|error| error.kind()),
            Some(io::ErrorKind::StorageFull)
        );
        assert_eq!(failed(writer.write_field_bytes(&[0])), WRITING_FAILED);
        assert_eq!(failed(writer.end_field()), WRITING_FAILED);
        assert_eq!(failed(writer.begin_field(&description)), WRITING_FAILED);
    }

    #[test]
    fn a_field_whose_values_do_not_fit_its_description_is_refused() {
        let description = elevation().description().clone();
        assert_refused(Field::new(description.clone(), Values::I16(vec![0; 10])));
        assert_refused(Field::new(
            description.clone(),
            Values::U8(vec![0; description.value_count()]),
        ));
        let named = FieldDescription {
            layer_count: 2,
            layer_names: LayerNames::Named(vec!["gold".to_owned()]),
            ..description
        };
        assert_refused(Field::new(
            named.clone(),
            Values::I16(vec![0; named.value_count()]),
        ));
    }

    #[test]
    fn a_file_that_is_not_a_planet_or_is_of_another_version_is_refused() {
        let mut other = written(&[biome()]);
        other[0] = b'x';
        assert_refused(PlanetReader::open(Cursor::new(other)));
        for version in [VERSION - 1, VERSION + 1] {
            let mut bytes = written(&[biome()]);
            bytes[MAGIC.len()..MAGIC.len() + size_of::<u32>()]
                .copy_from_slice(&u32::to_le_bytes(version));
            assert_refused(PlanetReader::open(Cursor::new(bytes)));
        }
    }
}
