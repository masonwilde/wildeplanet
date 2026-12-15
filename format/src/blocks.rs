//! How a grid is cut into blocks, the squares of cells a reader inflates one at a time. The
//! ground and every field are cut by this one rule, so a field on the ground's grid has the
//! ground's blocks.

use std::io;
use std::ops::Range;

use crate::bytes::{ByteReader, malformed};
use crate::cube::{CubeGrid, Face};

/// The cells a side of the blocks a grid is given unless it says otherwise. Measured on the
/// test planet's ground at 1,024 cells a face (`examples/block_sizes.rs`, 2026-12-12): blocks
/// of 128 a side make the file 1.8% smaller and take four times as long to read whole, 1.80 ms
/// against 0.46 ms, and blocks of 32 a side make the file 7.5% larger.
pub const DEFAULT_BLOCK_SIDE: u32 = 64;

/// The most cells a block has a side. Chosen: room to measure blocks far larger than the
/// default, and a bound on the cells a file can make a reader hold for one block.
pub const MAX_BLOCK_SIDE: u32 = 1024;

/// Which block of a grid: its face, and its row and column among the face's blocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct BlockId {
    pub face: Face,
    pub row: u32,
    pub column: u32,
}

/// A square of a face's cells, two to the power of its level a side: one cell at level nought,
/// four at one, and so on up to the whole face. Its row and column count tiles of its own level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tile {
    pub face: Face,
    pub level: u32,
    pub row: u32,
    pub column: u32,
}

/// The cells of a tile that lie in one block: the block, and the rows and columns of the face
/// the tile covers within it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TilePart {
    pub block: BlockId,
    pub rows: Range<u32>,
    pub columns: Range<u32>,
}

/// A cell of a grid in blocks that a sample of a narrower grid is read from.
pub(crate) struct SampledCell {
    /// Where the cell's block stands among the blocks.
    pub(crate) block_index: usize,
    pub(crate) block: BlockId,
    /// Where the cell stands among its block's cells.
    pub(crate) cell: usize,
    /// The sample of the narrower grid that is read from the cell.
    pub(crate) sample: usize,
}

/// The grid a blocked grid is sampled on when `cells_per_side` is asked for: that wide, or as
/// wide as the grid itself where that is less, and for each of its samples the cell its middle
/// falls in. The cells are sorted by block and, within a block, by sample.
pub(crate) fn sampled_cells(
    blocks: BlockLayout,
    cells_per_side: u32,
) -> io::Result<(CubeGrid, Vec<SampledCell>)> {
    let grid = CubeGrid::new(cells_per_side.min(blocks.grid.cells_per_side()));
    let mut cells = Vec::with_capacity(grid.sample_count());
    for sample in 0..grid.sample_count() {
        let (face, row, column) = grid.sample_at(sample);
        let middle = grid.sample_direction(face, row, column);
        let (face, row, column) = blocks.grid.sample_containing(middle);
        let (block, cell) = blocks.block_and_cell_index(face, row, column);
        cells.push(SampledCell {
            block_index: blocks.block_index(block)?,
            block,
            cell,
            sample,
        });
    }
    cells.sort_unstable_by_key(|cell| (cell.block_index, cell.sample));
    Ok((grid, cells))
}

/// A grid and the blocks it is cut into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BlockLayout {
    pub grid: CubeGrid,
    /// How many cells a side a block has, a power of two up to [`MAX_BLOCK_SIDE`] that divides
    /// the grid's side.
    pub block_side: u32,
}

impl BlockLayout {
    /// The blocks a grid is given unless it says otherwise: the largest up to
    /// [`DEFAULT_BLOCK_SIDE`] a side that divide it.
    pub fn new(grid: CubeGrid) -> BlockLayout {
        let block_side = 1
            << grid
                .cells_per_side()
                .trailing_zeros()
                .min(DEFAULT_BLOCK_SIDE.trailing_zeros());
        BlockLayout { grid, block_side }
    }

    /// Refuses blocks that do not cut their grid, and more of them than can be counted.
    pub(crate) fn validate(self) -> io::Result<BlockLayout> {
        if !self.block_side.is_power_of_two()
            || self.block_side > MAX_BLOCK_SIDE
            || self.grid.cells_per_side() % self.block_side != 0
        {
            return Err(malformed(
                "a block's side is not a power of two that divides its grid's",
            ));
        }
        let blocks_per_side = self.blocks_per_side() as usize;
        let countable = blocks_per_side
            .checked_mul(blocks_per_side)
            .and_then(|blocks| blocks.checked_mul(Face::ALL.len()))
            .is_some();
        if !countable {
            return Err(malformed("more blocks than can be counted"));
        }
        Ok(self)
    }

    pub fn blocks_per_side(&self) -> u32 {
        self.grid.cells_per_side() / self.block_side
    }

    /// How many blocks the grid has.
    pub fn block_count(&self) -> usize {
        Face::ALL.len() * (self.blocks_per_side() as usize).pow(2)
    }

    pub fn cells_per_block(&self) -> usize {
        (self.block_side as usize).pow(2)
    }

    /// Every block in the order a file holds them: face by face, row by row, along a row.
    pub fn block_ids(&self) -> impl Iterator<Item = BlockId> + use<> {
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

    /// Where a block stands in [`BlockLayout::block_ids`], refusing one off its face.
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

    /// The blocks a tile reaches, in the blocks' order, each with the tile's cells in it,
    /// refusing a tile off its face.
    pub fn tile_parts(&self, tile: Tile) -> io::Result<Vec<TilePart>> {
        let (rows, columns) = self.tile_rows_and_columns(tile)?;
        let block_side = self.block_side;
        let block_range =
            |cells: &Range<u32>| cells.start / block_side..=(cells.end - 1) / block_side;
        let clip_to_block = |cells: &Range<u32>, block_coordinate: u32| {
            cells.start.max(block_coordinate * block_side)
                ..cells.end.min((block_coordinate + 1) * block_side)
        };
        let mut parts = Vec::new();
        for row in block_range(&rows) {
            for column in block_range(&columns) {
                parts.push(TilePart {
                    block: BlockId {
                        face: tile.face,
                        row,
                        column,
                    },
                    rows: clip_to_block(&rows, row),
                    columns: clip_to_block(&columns, column),
                });
            }
        }
        Ok(parts)
    }

    /// The rows and the columns of its face a tile covers, refusing a tile off its face.
    fn tile_rows_and_columns(&self, tile: Tile) -> io::Result<(Range<u32>, Range<u32>)> {
        let off_face = || io::Error::new(io::ErrorKind::InvalidInput, "a tile off its face");
        let cells_per_side = u64::from(self.grid.cells_per_side());
        let tile_side = 1u64
            .checked_shl(tile.level)
            .filter(|&tile_side| tile_side <= cells_per_side)
            .ok_or_else(off_face)?;
        let tile_range = |tile_coordinate: u32| {
            let first = u64::from(tile_coordinate) * tile_side;
            (first + tile_side <= cells_per_side)
                .then(|| first as u32..(first + tile_side) as u32)
                .ok_or_else(off_face)
        };
        Ok((tile_range(tile.row)?, tile_range(tile.column)?))
    }

    /// The same grid cut into blocks of another side.
    pub fn with_block_side(self, block_side: u32) -> BlockLayout {
        BlockLayout { block_side, ..self }
    }

    /// Appends the grid's cells a side and the block side, a `u32` each.
    pub(crate) fn encode(&self, into: &mut Vec<u8>) {
        into.extend_from_slice(&self.grid.cells_per_side().to_le_bytes());
        into.extend_from_slice(&self.block_side.to_le_bytes());
    }

    pub(crate) fn decode(from: &mut ByteReader<'_>) -> io::Result<BlockLayout> {
        let grid = CubeGrid::decode(from)?;
        let block_side = from.u32()?;
        BlockLayout { grid, block_side }.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planet::tests::assert_refused;

    #[test]
    fn a_grid_is_given_the_largest_blocks_up_to_the_default_that_divide_it() {
        assert_eq!(
            BlockLayout::new(CubeGrid::new(128)).block_side,
            DEFAULT_BLOCK_SIDE
        );
        assert_eq!(BlockLayout::new(CubeGrid::new(24)).block_side, 8);
        assert_eq!(BlockLayout::new(CubeGrid::new(2)).block_side, 2);
    }

    #[test]
    fn blocks_that_do_not_cut_their_grid_are_refused() {
        let grid = CubeGrid::new(24);
        for block_side in [0, 3, 16, 2 * MAX_BLOCK_SIDE] {
            assert_refused(BlockLayout { grid, block_side }.validate());
        }
        BlockLayout {
            grid,
            block_side: 4,
        }
        .validate()
        .unwrap();
    }

    #[test]
    fn every_cell_is_in_one_block_at_the_place_its_block_lists_it() {
        let block_layout = BlockLayout {
            grid: CubeGrid::new(8),
            block_side: 4,
        };
        let mut seen = vec![false; block_layout.grid.sample_count()];
        for (index, block) in block_layout.block_ids().enumerate() {
            assert_eq!(block_layout.block_index(block).unwrap(), index);
            for (cell, (row, column)) in block_layout.block_cells(block).enumerate() {
                assert_eq!(
                    block_layout.block_and_cell_index(block.face, row, column),
                    (block, cell)
                );
                let sample = block_layout.grid.sample_index(block.face, row, column);
                assert!(!std::mem::replace(&mut seen[sample], true));
            }
        }
        assert!(seen.into_iter().all(|seen| seen));
    }

    #[test]
    fn a_tiles_parts_are_its_cells_block_by_block() {
        let block_layout = BlockLayout {
            grid: CubeGrid::new(16),
            block_side: 4,
        };
        let tile = |level, row, column| Tile {
            face: Face::PlusY,
            level,
            row,
            column,
        };
        let within_a_block = block_layout.tile_parts(tile(1, 3, 6)).unwrap();
        assert_eq!(
            within_a_block,
            [TilePart {
                block: BlockId {
                    face: Face::PlusY,
                    row: 1,
                    column: 3
                },
                rows: 6..8,
                columns: 12..14,
            }]
        );
        let part = |row: u32, column: u32, rows, columns| TilePart {
            block: BlockId {
                face: Face::PlusY,
                row,
                column,
            },
            rows,
            columns,
        };
        assert_eq!(
            block_layout.tile_parts(tile(3, 1, 0)).unwrap(),
            [
                part(2, 0, 8..12, 0..4),
                part(2, 1, 8..12, 4..8),
                part(3, 0, 12..16, 0..4),
                part(3, 1, 12..16, 4..8),
            ]
        );
        assert_eq!(block_layout.tile_parts(tile(4, 0, 0)).unwrap().len(), 16);
        for off_face in [tile(5, 0, 0), tile(3, 2, 0), tile(0, 0, 16)] {
            assert_eq!(
                block_layout.tile_parts(off_face).unwrap_err().kind(),
                io::ErrorKind::InvalidInput
            );
        }
    }
}
