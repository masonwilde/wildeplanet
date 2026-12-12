//! How a planet's ground is cut into blocks and bands.

use std::io;
use std::sync::Arc;

use crate::bytes::{ByteReader, malformed};
use crate::columns::{Columns, NameTable, RecordedTraits};
use crate::cube::{CubeGrid, Face};

/// The name of the ground's section.
pub const SECTION_NAME: &str = "ground";

/// The cells a side of the blocks a planet is given unless it says otherwise. Measured on the
/// test planet at 1,024 cells a face (`examples/block_sizes.rs`, 2026-12-12): blocks of 128 a
/// side make the file 1.8% smaller and take four times as long to read whole, 1.80 ms against
/// 0.46 ms, and blocks of 32 a side make the file 7.5% larger.
pub const DEFAULT_BLOCK_SIDE: u32 = 64;

/// The most cells a block has a side. Chosen: room to measure blocks far larger than the
/// default, and a bound on the cells a file can make a reader hold for one block.
pub const MAX_BLOCK_SIDE: u32 = 1024;

/// How deep under the solid ground the first band of strata reaches, in metres. Chosen: soil,
/// loose deposits and the first rock, what a game shapes its terrain from.
pub const DEFAULT_FIRST_BAND_DEPTH_M: f32 = 100.0;

/// The piece of a block that is its surface. Its bands follow, the first band next.
pub(super) const SURFACE_PIECE: usize = 0;

/// How a planet's ground is cut: its grid, its blocks, its bands and the names it numbers by.
#[derive(Clone, Debug)]
pub struct GroundLayout {
    pub grid: CubeGrid,
    /// How many cells a side a block has, a power of two up to [`MAX_BLOCK_SIDE`] that divides
    /// the grid's side.
    pub block_side: u32,
    /// How deep under the solid ground each band after the first begins, in metres, deepening.
    /// The first band begins at the ground.
    pub band_tops_m: Vec<f32>,
    pub recorded_traits: RecordedTraits,
    pub names: Arc<NameTable>,
}

/// Which block of a planet: its face, and its row and column among the face's blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockId {
    pub face: Face,
    pub row: u32,
    pub column: u32,
}

/// Layouts are the same where they cut the same grid the same way and number by the same
/// names. Layouts sharing one name table, as a planet's blocks do, are told so without the
/// names being read.
impl PartialEq for GroundLayout {
    fn eq(&self, other: &Self) -> bool {
        self.grid == other.grid
            && self.block_side == other.block_side
            && self.band_tops_m == other.band_tops_m
            && self.recorded_traits == other.recorded_traits
            && self.has_names(&other.names)
    }
}

/// How deep under the solid ground a stratum's bottom lies whose top lies this deep. A stratum
/// of thickness not known reaches down without end, so nothing under it is nearer the ground
/// than any depth. A writer refuses a stratum of thickness under nought, and one a file holds
/// all the same counts as nought, so depth never lessens down a column.
pub(super) fn bottom_depth_m(top_depth_m: f32, thickness_m: f32) -> f32 {
    top_depth_m
        + if thickness_m.is_nan() {
            f32::INFINITY
        } else {
            thickness_m.max(0.0)
        }
}

impl GroundLayout {
    /// The layout a planet on this grid is given unless it says otherwise: the largest blocks up
    /// to [`DEFAULT_BLOCK_SIDE`] a side that divide the grid, two bands cut at [`DEFAULT_FIRST_BAND_DEPTH_M`],
    /// and every material and form this crate knows.
    ///
    /// Not every grid can be written with it. The directory lists two `u32` for each piece and
    /// is at most 64 MiB, so a ground has at most 8,388,608 pieces less the few its layout's
    /// own bytes take, which is about 2.79 million blocks of a surface and two bands (worked
    /// out). With
    /// blocks of 64 a side a face of 32,768 cells fits and one of 65,536 does not. A side with
    /// few factors of two gets small blocks and runs out far sooner: an odd side over 682, and
    /// 1,366, are refused by [`PlanetWriter::begin_ground`](crate::planet::PlanetWriter).
    pub fn new(grid: CubeGrid, recorded_traits: RecordedTraits) -> GroundLayout {
        let block_side = 1
            << grid
                .cells_per_side()
                .trailing_zeros()
                .min(DEFAULT_BLOCK_SIDE.trailing_zeros());
        GroundLayout {
            grid,
            block_side,
            band_tops_m: vec![DEFAULT_FIRST_BAND_DEPTH_M],
            recorded_traits,
            names: Arc::new(NameTable::known()),
        }
    }

    /// Refuses a layout whose blocks do not cut its grid, whose bands do not deepen from the
    /// ground, or that has more pieces than can be counted.
    pub(super) fn validate(self) -> io::Result<GroundLayout> {
        let cells_per_side = self.grid.cells_per_side();
        if !self.block_side.is_power_of_two()
            || self.block_side > MAX_BLOCK_SIDE
            || cells_per_side % self.block_side != 0
        {
            return Err(malformed(
                "a block's side is not a power of two that divides its grid's",
            ));
        }
        let deepening = self.band_tops_m.windows(2).all(|pair| pair[0] < pair[1]);
        let from_the_ground = self.band_tops_m.first().is_none_or(|&first| first > 0.0);
        let finite = self.band_tops_m.iter().all(|top_m| top_m.is_finite());
        if !deepening || !from_the_ground || !finite || self.band_count() > usize::from(u8::MAX) {
            return Err(malformed("the bands do not deepen from the ground"));
        }
        if self.checked_piece_count().is_none() {
            return Err(malformed("more blocks than can be counted"));
        }
        Ok(self)
    }

    /// Whether these columns number by the layout's names and record its traits, so their
    /// strata can be stored as they are.
    pub fn accepts(&self, columns: &Columns) -> bool {
        self.has_names(columns.names()) && columns.recorded_traits() == self.recorded_traits
    }

    fn has_names(&self, names: &Arc<NameTable>) -> bool {
        Arc::ptr_eq(names, &self.names) || **names == *self.names
    }

    /// How many bands a block's strata are stored in.
    pub fn band_count(&self) -> usize {
        self.band_tops_m.len() + 1
    }

    /// The band a stratum lies in whose top is this deep under the solid ground.
    pub fn band_of(&self, top_depth_m: f32) -> usize {
        self.band_tops_m
            .iter()
            .take_while(|&&band_top_m| band_top_m <= top_depth_m)
            .count()
    }

    /// How many bands from the first hold a stratum whose top lies less than this deep under
    /// the solid ground. The first band always does, since water and ice lie in it.
    pub fn band_count_above(&self, depth_m: f32) -> usize {
        1 + self
            .band_tops_m
            .iter()
            .take_while(|&&band_top_m| band_top_m < depth_m)
            .count()
    }

    pub fn blocks_per_side(&self) -> u32 {
        self.grid.cells_per_side() / self.block_side
    }

    /// How many blocks the planet has.
    pub fn block_count(&self) -> usize {
        Face::ALL.len() * (self.blocks_per_side() as usize).pow(2)
    }

    pub fn cells_per_block(&self) -> usize {
        (self.block_side as usize).pow(2)
    }

    /// Every block in the order the file holds them: face by face, row by row, along a row.
    pub fn blocks(&self) -> impl Iterator<Item = BlockId> + use<> {
        let blocks_per_side = self.blocks_per_side();
        Face::ALL.into_iter().flat_map(move |face| {
            (0..blocks_per_side).flat_map(move |row| {
                (0..blocks_per_side).map(move |column| BlockId { face, row, column })
            })
        })
    }

    /// The row and column on its face of each of a block's cells, in the order a block holds
    /// them: row by row, along a row.
    pub fn block_cells(&self, block: BlockId) -> impl Iterator<Item = (u32, u32)> + use<> {
        let side = self.block_side;
        let (first_row, first_column) = (block.row * side, block.column * side);
        (first_row..first_row + side).flat_map(move |row| {
            (first_column..first_column + side).map(move |column| (row, column))
        })
    }

    /// The block a cell lies in and where the cell stands among the block's cells.
    pub fn block_and_cell_index(&self, face: Face, row: u32, column: u32) -> (BlockId, usize) {
        let side = self.block_side;
        (
            BlockId {
                face,
                row: row / side,
                column: column / side,
            },
            ((row % side) * side + column % side) as usize,
        )
    }

    /// Where a block stands in [`GroundLayout::blocks`], refusing one off its face.
    pub fn block_index(&self, block: BlockId) -> io::Result<usize> {
        let blocks_per_side = self.blocks_per_side();
        if block.row >= blocks_per_side || block.column >= blocks_per_side {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a block off its face",
            ));
        }
        let blocks_per_side = blocks_per_side as usize;
        Ok(
            (block.face.index() * blocks_per_side + block.row as usize) * blocks_per_side
                + block.column as usize,
        )
    }

    /// A block's surface and each of its bands.
    pub(super) fn pieces_per_block(&self) -> usize {
        1 + self.band_count()
    }

    fn checked_piece_count(&self) -> Option<usize> {
        let blocks_per_side = usize::try_from(self.blocks_per_side()).ok()?;
        Face::ALL
            .len()
            .checked_mul(blocks_per_side.checked_mul(blocks_per_side)?)?
            .checked_mul(self.pieces_per_block())
    }

    /// How many pieces the planet's ground has, of a layout that passed [`Self::validate`].
    pub(super) fn piece_count(&self) -> usize {
        self.block_count() * self.pieces_per_block()
    }

    pub(super) fn encode(&self, into: &mut Vec<u8>) -> io::Result<()> {
        into.extend_from_slice(&self.grid.cells_per_side().to_le_bytes());
        into.extend_from_slice(&self.block_side.to_le_bytes());
        into.push(self.recorded_traits.to_byte());
        into.push(
            u8::try_from(self.band_tops_m.len())
                .map_err(|_| malformed("more bands than a byte counts"))?,
        );
        self.band_tops_m
            .iter()
            .for_each(|top_m| into.extend_from_slice(&top_m.to_le_bytes()));
        self.names.encode(into)
    }

    pub(super) fn decode(from: &mut ByteReader<'_>) -> io::Result<GroundLayout> {
        let grid = CubeGrid::decode(from)?;
        let block_side = from.u32()?;
        let recorded_traits = RecordedTraits::from_byte(from.u8()?);
        let band_tops_m = (0..from.u8()?)
            .map(|_| from.f32())
            .collect::<io::Result<_>>()?;
        let names = Arc::new(NameTable::decode(from)?);
        GroundLayout {
            grid,
            block_side,
            band_tops_m,
            recorded_traits,
            names,
        }
        .validate()
    }
}
