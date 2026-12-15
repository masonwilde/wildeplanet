//! Reading a field a block or a tile at a time, or whole.

use std::io::{self, Read, Seek};

use super::{Field, FieldDescription, Values};
use crate::blocks::{BlockId, BlockLayout, SampledCell, Tile, TilePart, sampled_cells};
use crate::bytes::{ByteReader, malformed};
use crate::cube::Face;
use crate::deflate::{map_in_parallel, thread_count};
use crate::pieces::{MAX_INFLATION_RATIO, PieceLocation};
use crate::planet::{DirectoryEntry, PlanetReader, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};

pub(super) const OVER_INFLATION_LIMIT: &str = "a field holds more than its bytes could inflate to";

/// The cells of a tile that lie in one block, with their values layer after layer, each layer
/// row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldPatch {
    pub face: Face,
    /// The patch's first cell among its face's cells.
    pub first_row: u32,
    pub first_column: u32,
    pub row_count: u32,
    pub column_count: u32,
    pub values: Values,
}

/// What a field's entry says: what the field is and where each block's piece lies.
struct FieldSection {
    description: FieldDescription,
    locations: Vec<PieceLocation>,
    /// How many bytes the field's pieces take in the file together.
    section_len: u64,
}

impl FieldSection {
    /// A field's entry read, its first piece taken to lie at `first_offset`, refusing pieces
    /// that are not one a block each inflating to exactly a block's values.
    fn decode(entry: &DirectoryEntry, first_offset: u64) -> io::Result<FieldSection> {
        let mut rest = ByteReader(entry.description());
        let description = FieldDescription::decode(&entry.name, &mut rest)?;
        let block_len = description
            .block_len_bytes()
            .expect("a description that decoded has blocks a piece holds");
        let locations = PieceLocation::decode_all(
            &mut rest,
            description.blocks.block_count(),
            first_offset,
            entry.deflated_len,
            |_, inflated_len| inflated_len == block_len,
        )?;
        Ok(FieldSection {
            description,
            locations,
            section_len: entry.deflated_len,
        })
    }

    fn read_block(&self, from: &impl ReadAt, block: BlockId) -> io::Result<Values> {
        let piece = self.locations[self.description.blocks.block_index(block)?];
        Ok(Values::decode(
            self.description.stored_type,
            &piece.inflate(from)?,
        ))
    }

    /// The field whole, refusing one that says it holds more than its bytes in the file could
    /// inflate to, before room is made for it.
    fn read_field(&self, from: &impl ReadAt) -> io::Result<Field> {
        let inflated_len: u64 = self
            .locations
            .iter()
            .map(|piece| u64::from(piece.inflated_len))
            .sum();
        if inflated_len > self.section_len.saturating_mul(MAX_INFLATION_RATIO as u64) {
            return Err(malformed(OVER_INFLATION_LIMIT));
        }
        Field::from_blocks(self.description.clone(), |block| {
            self.read_block(from, block)
        })
    }
}

/// A field open for reading. It holds where every block's piece lies and nothing else, and
/// every read is through a shared reference, so many threads read at once.
pub struct FieldReader<R> {
    from: R,
    pieces: FieldSection,
}

impl<R: ReadAt> FieldReader<R> {
    /// Opens the field of this name, reading where its blocks lie and none of them, none where
    /// the file holds no field so named.
    pub fn open(from: R, name: &str) -> io::Result<Option<Self>> {
        let planet = PlanetReader::open(PositionedReader::at_start(&from)?)?;
        let Some(entry) = field_entry(&planet, name) else {
            return Ok(None);
        };
        let pieces = FieldSection::decode(entry, entry.offset())?;
        Ok(Some(FieldReader { from, pieces }))
    }

    pub fn description(&self) -> &FieldDescription {
        &self.pieces.description
    }

    /// One block's values: layer after layer, each the block's cells in the block's order.
    pub fn read_block(&self, block: BlockId) -> io::Result<Values> {
        self.pieces.read_block(&self.from, block)
    }

    /// A tile's values, handed to `on_patch` a block at a time, in the blocks' order. A tile no
    /// larger than a block is one patch cropped from its block.
    pub fn read_tile(
        &self,
        tile: Tile,
        mut on_patch: impl FnMut(FieldPatch) -> io::Result<()>,
    ) -> io::Result<()> {
        let description = &self.pieces.description;
        for part in description.blocks.tile_parts(tile)? {
            let block_values = self.read_block(part.block)?;
            let values = block_values.gather(tile_part_value_indices(description, &part));
            on_patch(FieldPatch {
                face: part.block.face,
                first_row: part.rows.start,
                first_column: part.columns.start,
                row_count: part.rows.len() as u32,
                column_count: part.columns.len() as u32,
                values,
            })?;
        }
        Ok(())
    }

    /// The field whole.
    pub fn read_field(&self) -> io::Result<Field> {
        self.pieces.read_field(&self.from)
    }

    /// The field on a grid of `cells_per_side`, or on its own where that is no wider: each
    /// sample takes the field's stored numbers at the sample's middle, in every layer, the
    /// field's own and no blend of several.
    ///
    /// It holds a block a thread and the numbers taken, never the field. Every block a
    /// sample's middle falls in is inflated.
    pub fn read_sampled(&self, cells_per_side: u32) -> io::Result<Field>
    where
        R: Sync,
    {
        let description = &self.pieces.description;
        let (grid, taken) = sampled_cells(description.blocks, cells_per_side)?;
        let layers = 0..description.layer_count as usize;
        let cells_per_block = description.blocks.cells_per_block();
        let taken_by_block: Vec<&[SampledCell]> = taken
            .chunk_by(|one, next| one.block_index == next.block_index)
            .collect();
        let read_block = |_: &mut (), taken: &&[SampledCell]| {
            let values = self.read_block(taken[0].block)?;
            let places = taken.iter().flat_map(|taken| {
                let layers = layers.clone();
                layers.map(move |layer| layer * cells_per_block + taken.cell)
            });
            Ok(values.gather(places))
        };
        let blocks_taken = map_in_parallel(&taken_by_block, thread_count(), || (), read_block)
            .into_iter()
            .collect::<io::Result<Vec<Values>>>()?;

        let sample_count = grid.sample_count();
        let mut values = Values::zeroed(description.stored_type, layers.len() * sample_count);
        for (taken, block_values) in taken_by_block.iter().zip(&blocks_taken) {
            let places = taken.iter().flat_map(|taken| {
                let layers = layers.clone();
                layers.map(move |layer| layer * sample_count + taken.sample)
            });
            values.scatter(places, block_values);
        }
        let sampled = FieldDescription {
            blocks: BlockLayout::new(grid),
            ..description.clone()
        };
        Field::new(sampled, values)
    }
}

/// Where the values of a tile's part of a block stand among the block's values: layer after
/// layer, each row by row.
fn tile_part_value_indices(
    description: &FieldDescription,
    part: &TilePart,
) -> impl Iterator<Item = usize> {
    let block_layout = description.blocks;
    let cells_per_block = block_layout.cells_per_block();
    let (face, rows, columns) = (part.block.face, part.rows.clone(), part.columns.clone());
    (0..description.layer_count as usize).flat_map(move |layer| {
        let columns = columns.clone();
        rows.clone().flat_map(move |row| {
            columns.clone().map(move |column| {
                let (_, cell) = block_layout.block_and_cell_index(face, row, column);
                layer * cells_per_block + cell
            })
        })
    })
}

fn field_entry<'a, R>(planet: &'a PlanetReader<R>, name: &str) -> Option<&'a DirectoryEntry>
where
    R: Read + Seek,
{
    planet
        .entry(name)
        .filter(|entry| entry.kind == SectionKind::Field)
}

impl<R: Read + Seek> PlanetReader<R> {
    /// The field of this name held whole, none where the file holds no field so named.
    pub fn read_field(&mut self, name: &str) -> io::Result<Option<Field>> {
        let Some(entry) = field_entry(self, name) else {
            return Ok(None);
        };
        let pieces = FieldSection::decode(entry, 0)?;
        let section = self.read_section_bytes(entry.offset(), pieces.section_len)?;
        pieces.read_field(&section).map(Some)
    }

    /// What the directory says of a field without inflating it, none where there is no such
    /// field.
    pub fn field_description(&self, name: &str) -> io::Result<Option<FieldDescription>> {
        field_entry(self, name)
            .map(|entry| FieldSection::decode(entry, 0).map(|pieces| pieces.description))
            .transpose()
    }
}
