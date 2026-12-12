//! Writing a planet's ground a block at a time.

use std::io::{self, Write};
use std::sync::Arc;

use flate2::Compression;
use flate2::write::DeflateEncoder;

use super::layout::{GroundLayout, SECTION_NAME, bottom_depth_m};
use super::piece::{Band, Surface};
use crate::blocks::BlockId;
use crate::bytes::malformed;
use crate::columns::{Column, ColumnState, Columns, Stratum};
use crate::deflate::{map_in_parallel, thread_count};
use crate::planet::{MAX_DIRECTORY_BYTES, PlanetWriter, SectionKind};

/// The bytes the section's description takes for a piece: how long it is deflated and
/// inflated, a `u32` each.
pub(super) const PIECE_LENGTHS_BYTES: usize = 2 * size_of::<u32>();

/// How many blocks a thread fills and deflates before the file takes them, so a thread is
/// started for several blocks and not for one. Measured on the test planet at 8,192 cells a
/// face (2026-12-12): 98,304 blocks in 12.6 s on 32 threads, at most 4.1 ms a block.
const BLOCKS_PER_THREAD: usize = 8;

/// One block's cells being gathered for writing, row by row.
#[derive(Clone, Debug)]
pub struct Block {
    layout: GroundLayout,
    surface: Surface,
    bands: Vec<Band>,
    /// The column of the cell being pushed from strata, kept for the room it has taken.
    scratch_columns: Columns,
}

impl Block {
    /// A block of no cells yet, of a planet laid out so.
    pub fn new(layout: &GroundLayout) -> Block {
        let bands = (0..layout.band_count())
            .map(|_| Band::new(layout))
            .collect();
        let scratch_columns = Columns::new(Arc::clone(&layout.names), layout.recorded_traits);
        Block {
            layout: layout.clone(),
            surface: Surface::default(),
            bands,
            scratch_columns,
        }
    }

    /// Removes the block's cells, keeping the room they took, so one block gathers another's.
    pub fn clear(&mut self) {
        self.surface.elevation_m.clear();
        self.surface.water_depth_m.clear();
        for band in &mut self.bands {
            band.columns.clear();
            band.has_deeper_strata.clear();
        }
    }

    /// Adds the block's next cell: how high its column's top stands in whole metres, its own
    /// state and its strata from the top down.
    pub fn push(
        &mut self,
        elevation_m: i16,
        state: ColumnState,
        strata: &[Stratum],
    ) -> io::Result<()> {
        self.scratch_columns.clear();
        self.scratch_columns.push(state, strata)?;
        push_column(
            &self.layout,
            &mut self.surface,
            &mut self.bands,
            elevation_m,
            self.scratch_columns.column(0),
        )
    }

    /// Adds the block's next cell from a column held already, numbered by the layout's names
    /// and recording its traits. Water and ice on top go in the first band, and each stratum
    /// under them in the band its top's depth under the solid ground falls in, whole.
    pub fn push_column(&mut self, elevation_m: i16, column: Column<'_>) -> io::Result<()> {
        push_column(
            &self.layout,
            &mut self.surface,
            &mut self.bands,
            elevation_m,
            column,
        )
    }

    /// The block's pieces deflated, refusing a block short of its cells. This is most of the
    /// work of writing a block and needs nothing shared, so blocks are deflated on many threads.
    pub fn deflate(&self) -> io::Result<DeflatedBlock> {
        if self.surface.elevation_m.len() != self.layout.blocks.cells_per_block() {
            return Err(malformed("a block short of its cells"));
        }
        let mut bytes = Vec::new();
        self.surface.encode(&mut bytes);
        let mut pieces = Vec::with_capacity(self.layout.pieces_per_block());
        pieces.push(deflate_piece(&bytes)?);
        // A band stored as no bytes reads as having nothing deeper, so one is stored that way
        // only when no deeper band has strata either.
        let deepest_stored = self
            .bands
            .iter()
            .rposition(|band| band.columns.strata_len() > 0)
            .unwrap_or(0);
        for (index, band) in self.bands.iter().enumerate() {
            if index > deepest_stored {
                pieces.push(DeflatedPiece::default());
                continue;
            }
            bytes.clear();
            band.encode(&mut bytes, index == 0);
            pieces.push(deflate_piece(&bytes)?);
        }
        Ok(DeflatedBlock {
            layout: self.layout.clone(),
            pieces,
        })
    }
}

fn push_column(
    layout: &GroundLayout,
    surface: &mut Surface,
    bands: &mut [Band],
    elevation_m: i16,
    column: Column<'_>,
) -> io::Result<()> {
    if surface.elevation_m.len() == layout.blocks.cells_per_block() {
        return Err(malformed("more cells than a block holds"));
    }
    let source = column.owner();
    if !layout.accepts(source) {
        return Err(malformed(
            "a column numbered by other names or recording other traits than its planet's",
        ));
    }
    let strata = column.strata_range();
    let ground_start = strata.start + column.water_strata_count();
    let (mut band, mut band_start, mut top_depth_m) = (0, strata.start, 0.0f32);
    for index in ground_start..strata.end {
        let stratum_band = layout.band_of(top_depth_m);
        if stratum_band != band {
            bands[band].columns.extend_strata(source, band_start..index);
            (band, band_start) = (stratum_band, index);
        }
        top_depth_m = bottom_depth_m(top_depth_m, source.thicknesses_m()[index]);
    }
    bands[band]
        .columns
        .extend_strata(source, band_start..strata.end);
    let deepest_band = band;
    for (index, band) in bands.iter_mut().enumerate() {
        band.columns.end_column(if index == 0 {
            column.state()
        } else {
            ColumnState::default()
        })?;
        band.has_deeper_strata.push(index < deepest_band);
    }
    surface.elevation_m.push(elevation_m);
    surface.water_depth_m.push(
        column
            .water_depth_m()
            .round()
            .clamp(0.0, f32::from(u16::MAX)) as u16,
    );
    Ok(())
}

/// One piece of a block deflated, and how many bytes it inflates to. A piece with nothing in it
/// is no bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct DeflatedPiece {
    deflated: Vec<u8>,
    inflated_len: u32,
}

fn deflate_piece(bytes: &[u8]) -> io::Result<DeflatedPiece> {
    let too_long = || malformed("a block's piece too long to store");
    let inflated_len = u32::try_from(bytes.len()).map_err(|_| too_long())?;
    let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes)?;
    let deflated = encoder.finish()?;
    u32::try_from(deflated.len()).map_err(|_| too_long())?;
    Ok(DeflatedPiece {
        deflated,
        inflated_len,
    })
}

/// A block ready to be written into a ground of the layout it was gathered for.
#[derive(Clone, Debug, PartialEq)]
pub struct DeflatedBlock {
    layout: GroundLayout,
    pieces: Vec<DeflatedPiece>,
}

/// A planet's ground being written, block after block in
/// [`BlockLayout::block_ids`](crate::blocks::BlockLayout::block_ids)'s order.
pub struct GroundWriter<'a, W: Write> {
    writer: &'a mut PlanetWriter<W>,
    layout: GroundLayout,
    /// What the directory will say of the ground: its layout, then each piece's lengths.
    description: Vec<u8>,
    pieces_written: usize,
}

impl<W: Write> PlanetWriter<W> {
    /// Opens the planet's ground, to be written a block at a time, refusing a layout of more
    /// blocks than the directory can list ([`GroundLayout::new`] says how many that is).
    pub fn begin_ground(&mut self, layout: GroundLayout) -> io::Result<GroundWriter<'_, W>> {
        let layout = layout.validate()?;
        let mut description = Vec::new();
        layout.encode(&mut description)?;
        let description_len = layout
            .piece_count()
            .checked_mul(PIECE_LENGTHS_BYTES)
            .and_then(|len| len.checked_add(description.len()));
        if description_len.is_none_or(|len| len as u64 > MAX_DIRECTORY_BYTES) {
            return Err(malformed("more blocks than a directory can list"));
        }
        self.begin_pieces(SECTION_NAME, SectionKind::Ground)?;
        Ok(GroundWriter {
            writer: self,
            layout,
            description,
            pieces_written: 0,
        })
    }
}

impl<W: Write> GroundWriter<'_, W> {
    pub fn layout(&self) -> &GroundLayout {
        &self.layout
    }

    /// Writes the next block, refusing one gathered for another layout.
    pub fn write_block(&mut self, block: &DeflatedBlock) -> io::Result<()> {
        if block.layout != self.layout {
            return Err(malformed("a block of another layout"));
        }
        if self.pieces_written == self.layout.piece_count() {
            return Err(malformed("more blocks than the planet has"));
        }
        for piece in &block.pieces {
            self.writer
                .write_piece(&piece.deflated, u64::from(piece.inflated_len))?;
            self.description
                .extend_from_slice(&(piece.deflated.len() as u32).to_le_bytes());
            self.description
                .extend_from_slice(&piece.inflated_len.to_le_bytes());
        }
        self.pieces_written += block.pieces.len();
        Ok(())
    }

    /// Writes every block of a ground none of whose blocks are written yet. `fill_block` is
    /// handed each block's place and a block of no cells to push that block's cells into.
    /// Blocks are filled and deflated across threads a batch at a time, so only a batch is
    /// held at once, and through a batch each thread fills one block over and over for the room
    /// it has taken.
    pub fn write_every_block(
        &mut self,
        fill_block: impl Fn(BlockId, &mut Block) -> io::Result<()> + Sync,
    ) -> io::Result<()> {
        if self.pieces_written != 0 {
            return Err(malformed(
                "every block asked for of a ground with blocks written",
            ));
        }
        let layout = self.layout.clone();
        let blocks: Vec<BlockId> = layout.blocks.block_ids().collect();
        let threads = thread_count();
        let deflate_block = |block: &mut Block, &id: &BlockId| {
            block.clear();
            fill_block(id, block)?;
            block.deflate()
        };
        for batch in blocks.chunks(threads * BLOCKS_PER_THREAD) {
            let deflated = map_in_parallel(batch, threads, || Block::new(&layout), deflate_block);
            deflated
                .into_iter()
                .try_for_each(|block| self.write_block(&block?))?;
        }
        Ok(())
    }

    /// Closes the ground, refusing one short of its blocks.
    pub fn finish(self) -> io::Result<()> {
        if self.pieces_written != self.layout.piece_count() {
            return Err(malformed("the ground is short of its blocks"));
        }
        self.writer.end_pieces(self.description)
    }
}
