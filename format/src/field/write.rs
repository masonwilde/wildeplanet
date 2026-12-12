//! Writing a field a block at a time.

use std::io::{self, Write};

use super::{Field, FieldDescription, Values};
use crate::blocks::BlockId;
use crate::bytes::malformed;
use crate::pieces::{
    DeflatedPiece, check_no_block_written, description_len_with_pieces, map_blocks_in_batches,
};
use crate::planet::{PlanetWriter, SectionKind};

/// A field being written, block after block in
/// [`BlockLayout::block_ids`](crate::blocks::BlockLayout::block_ids)'s order.
pub struct FieldWriter<'a, W: Write> {
    writer: &'a mut PlanetWriter<W>,
    description: FieldDescription,
    /// What the directory will say of the field: its description, then each block's lengths.
    encoded_description: Vec<u8>,
    blocks_written: usize,
}

impl<W: Write> PlanetWriter<W> {
    /// Writes a field held whole.
    pub fn write_field(&mut self, field: &Field) -> io::Result<()> {
        let mut writer = self.begin_field(field.description().clone())?;
        writer.write_every_block(|block| Ok(field.block_values(block)))?;
        writer.finish()
    }

    /// Opens a field, to be written a block at a time, refusing one of more blocks than the
    /// directory can list.
    pub fn begin_field(&mut self, description: FieldDescription) -> io::Result<FieldWriter<'_, W>> {
        let description = description.validate()?;
        let encoded_description = description.encode()?;
        let description_len = description_len_with_pieces(
            description.blocks.block_count(),
            encoded_description.len(),
        )?;
        self.begin_section(&description.name, SectionKind::Field, description_len)?;
        Ok(FieldWriter {
            writer: self,
            description,
            encoded_description,
            blocks_written: 0,
        })
    }
}

/// A block's values deflated, refusing values of another type or count than a block of the
/// field holds.
fn deflate_block(description: &FieldDescription, values: &Values) -> io::Result<DeflatedPiece> {
    if values.stored_type() != description.stored_type
        || values.len() != description.block_value_count()
    {
        return Err(malformed(
            "a block's values are not those a block of its field holds",
        ));
    }
    DeflatedPiece::new(&values.encode())
}

impl<W: Write> FieldWriter<'_, W> {
    pub fn description(&self) -> &FieldDescription {
        &self.description
    }

    /// Writes the next block: its values layer after layer, each the block's cells in the
    /// block's order.
    pub fn write_block(&mut self, values: &Values) -> io::Result<()> {
        let piece = deflate_block(&self.description, values)?;
        self.write_piece(&piece)
    }

    /// Writes every block of a field none of whose blocks are written yet, asking
    /// `block_values` for each block's values. Blocks are asked for and deflated across threads
    /// a batch at a time, so only a batch is held at once.
    pub fn write_every_block(
        &mut self,
        block_values: impl Fn(BlockId) -> io::Result<Values> + Sync,
    ) -> io::Result<()> {
        check_no_block_written(self.blocks_written)?;
        let description = self.description.clone();
        map_blocks_in_batches(
            &description.blocks,
            || (),
            |(), block| deflate_block(&description, &block_values(block)?),
            |piece| self.write_piece(&piece),
        )
    }

    fn write_piece(&mut self, piece: &DeflatedPiece) -> io::Result<()> {
        if self.blocks_written == self.description.blocks.block_count() {
            return Err(malformed("more blocks than the field has"));
        }
        self.writer
            .write_piece(&piece.deflated, u64::from(piece.inflated_len))?;
        piece.encode_lengths(&mut self.encoded_description);
        self.blocks_written += 1;
        Ok(())
    }

    /// Closes the field, refusing one short of its blocks.
    pub fn finish(self) -> io::Result<()> {
        if self.blocks_written != self.description.blocks.block_count() {
            return Err(malformed("the field is short of its blocks"));
        }
        self.writer.end_section(self.encoded_description)
    }
}
