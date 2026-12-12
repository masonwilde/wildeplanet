//! The pieces a block is stored as: its surface, and its strata in bands of depth.

use std::io;
use std::sync::Arc;

use super::layout::GroundLayout;
use crate::bytes::{ByteReader, decode_numbers, malformed};
use crate::columns::{COLUMN_STATE_BYTES, ColumnState, Columns, MAX_STRATA, STRATUM_BYTES};

/// The tops of cells, row by row: how high each stands, and how much water and ice lie on it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Surface {
    /// How high the top of each cell's column stands in metres over the sea at nought, the
    /// water's or the ice's top where there is any.
    pub elevation_m: Vec<i16>,
    /// How deep water and ice stand on each cell's solid ground, in whole metres, nought on
    /// bare ground. The strata hold the true depth.
    pub water_depth_m: Vec<u16>,
}

impl Surface {
    /// The bytes a cell takes stored: its elevation and the water on it.
    const BYTES_PER_CELL: usize = size_of::<i16>() + size_of::<u16>();

    /// How high a cell's solid ground stands, in metres.
    pub fn solid_elevation_m(&self, cell: usize) -> i32 {
        i32::from(self.elevation_m[cell]) - i32::from(self.water_depth_m[cell])
    }

    /// The bytes the surface of this many cells takes stored.
    pub(super) fn encoded_len(cells: usize) -> usize {
        cells * Self::BYTES_PER_CELL
    }

    pub(super) fn encode(&self, into: &mut Vec<u8>) {
        into.extend(
            self.elevation_m
                .iter()
                .flat_map(|elevation_m| elevation_m.to_le_bytes()),
        );
        into.extend(
            self.water_depth_m
                .iter()
                .flat_map(|water_depth_m| water_depth_m.to_le_bytes()),
        );
    }

    pub(super) fn decode(cells: usize, bytes: &[u8]) -> io::Result<Surface> {
        if bytes.len() != Self::encoded_len(cells) {
            return Err(malformed("a block's surface does not fill its cells"));
        }
        let (elevation_m, water_depth_m) = bytes.split_at(cells * size_of::<i16>());
        Ok(Surface {
            elevation_m: decode_numbers(elevation_m, i16::from_le_bytes),
            water_depth_m: decode_numbers(water_depth_m, u16::from_le_bytes),
        })
    }
}

/// The strata of a block's cells whose tops lie in one band of depth, cell by cell in the
/// block's order.
#[derive(Clone, Debug, PartialEq)]
pub struct Band {
    /// Each cell's strata in this band from the top down. Only the first band's columns hold
    /// their own state, the bend and the erosion.
    pub columns: Columns,
    /// Whether each cell has strata in a deeper band.
    pub has_deeper_strata: Vec<bool>,
}

impl Band {
    /// A band of no cells yet.
    pub(super) fn new(layout: &GroundLayout) -> Band {
        Band {
            columns: Columns::new(Arc::clone(&layout.names), layout.recorded_traits),
            has_deeper_strata: Vec::new(),
        }
    }

    /// A band whose every cell has no strata here and none deeper.
    pub(super) fn of_empty_columns(layout: &GroundLayout) -> Band {
        let mut band = Band::new(layout);
        for _ in 0..layout.blocks.cells_per_block() {
            band.columns
                .end_column(ColumnState::default())
                .expect("a column of no strata");
        }
        band.has_deeper_strata = vec![false; layout.blocks.cells_per_block()];
        band
    }

    /// The bytes that come before a band's strata: each cell's count of strata, and a bit a
    /// cell for whether it has deeper strata.
    fn header_len(cells: usize) -> usize {
        cells + cells.div_ceil(u8::BITS as usize)
    }

    /// The most bytes a band of this many cells takes stored: every cell with the most strata
    /// a column holds, and its own state.
    pub(super) fn max_encoded_len(cells: usize) -> u64 {
        Self::header_len(cells) as u64
            + cells as u64 * (MAX_STRATA * STRATUM_BYTES + COLUMN_STATE_BYTES) as u64
    }

    pub(super) fn encode(&self, into: &mut Vec<u8>, with_column_state: bool) {
        into.reserve(
            Self::header_len(self.columns.len()) + self.columns.encoded_len(with_column_state),
        );
        into.extend(self.columns.strata_counts());
        let bits = |cells: &[bool]| {
            cells
                .iter()
                .enumerate()
                .fold(0u8, |bits, (bit, &has_deeper)| {
                    bits | u8::from(has_deeper) << bit
                })
        };
        into.extend(self.has_deeper_strata.chunks(u8::BITS as usize).map(bits));
        self.columns.encode(into, with_column_state);
    }

    pub(super) fn decode(
        layout: &GroundLayout,
        with_column_state: bool,
        bytes: &[u8],
    ) -> io::Result<Band> {
        let cells = layout.blocks.cells_per_block();
        let mut rest = ByteReader(bytes);
        let strata_counts = rest.bytes(cells)?;
        let bits = rest.bytes(cells.div_ceil(u8::BITS as usize))?;
        let has_deeper_strata = (0..cells)
            .map(|cell| bits[cell / u8::BITS as usize] >> (cell % u8::BITS as usize) & 1 != 0)
            .collect();
        let columns = Columns::decode(
            Arc::clone(&layout.names),
            layout.recorded_traits,
            strata_counts,
            with_column_state,
            &mut rest,
        )?;
        if !rest.is_empty() {
            return Err(malformed("a band holds more than its strata"));
        }
        Ok(Band {
            columns,
            has_deeper_strata,
        })
    }
}
