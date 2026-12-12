//! How a planet's ground is cut into blocks and bands.

use std::io;
use std::sync::Arc;

use crate::blocks::BlockLayout;
use crate::bytes::{ByteReader, malformed};
use crate::columns::{Columns, NameTable, RecordedTraits};
use crate::cube::CubeGrid;

/// The name of the ground's section.
pub const SECTION_NAME: &str = "ground";

/// How deep under the solid ground the first band of strata reaches, in metres. Chosen: soil,
/// loose deposits and the first rock, what a game shapes its terrain from.
pub const DEFAULT_FIRST_BAND_DEPTH_M: f32 = 100.0;

/// The piece of a block that is its surface. Its bands follow, the first band next.
pub(super) const SURFACE_PIECE: usize = 0;

/// How a planet's ground is cut: its grid's blocks, its bands and the names it numbers by.
#[derive(Clone, Debug)]
pub struct GroundLayout {
    pub blocks: BlockLayout,
    /// How deep under the solid ground each band after the first begins, in metres, deepening.
    /// The first band begins at the ground.
    pub band_tops_m: Vec<f32>,
    pub recorded_traits: RecordedTraits,
    pub names: Arc<NameTable>,
}

/// Layouts are the same where they cut the same grid the same way and number by the same
/// names. Layouts sharing one name table, as a planet's blocks do, are told so without the
/// names being read.
impl PartialEq for GroundLayout {
    fn eq(&self, other: &Self) -> bool {
        self.blocks == other.blocks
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
    /// The layout a planet on this grid is given unless it says otherwise: the blocks of
    /// [`BlockLayout::new`], two bands cut at [`DEFAULT_FIRST_BAND_DEPTH_M`], and every
    /// material and form this crate knows.
    ///
    /// Not every grid can be written with it. The directory lists two `u32` for each piece and
    /// is at most 64 MiB, so a ground has at most 8,388,608 pieces less the few its layout's
    /// own bytes take, which is about 2.79 million blocks of a surface and two bands (worked
    /// out). With
    /// blocks of 64 a side a face of 32,768 cells fits and one of 65,536 does not. A side with
    /// few factors of two gets small blocks and runs out far sooner: an odd side over 682, and
    /// 1,366, are refused by [`PlanetWriter::begin_ground`](crate::planet::PlanetWriter).
    pub fn new(grid: CubeGrid, recorded_traits: RecordedTraits) -> GroundLayout {
        GroundLayout {
            blocks: BlockLayout::new(grid),
            band_tops_m: vec![DEFAULT_FIRST_BAND_DEPTH_M],
            recorded_traits,
            names: Arc::new(NameTable::known()),
        }
    }

    /// The same layout with blocks of another side.
    pub fn with_block_side(mut self, block_side: u32) -> GroundLayout {
        self.blocks = self.blocks.with_block_side(block_side);
        self
    }

    pub fn grid(&self) -> CubeGrid {
        self.blocks.grid
    }

    /// Refuses a layout whose blocks do not cut its grid, whose bands do not deepen from the
    /// ground, or that has more pieces than can be counted.
    pub(super) fn validate(self) -> io::Result<GroundLayout> {
        self.blocks.validate()?;
        let deepening = self.band_tops_m.windows(2).all(|pair| pair[0] < pair[1]);
        let from_the_ground = self.band_tops_m.first().is_none_or(|&first| first > 0.0);
        let finite = self.band_tops_m.iter().all(|top_m| top_m.is_finite());
        if !deepening || !from_the_ground || !finite || self.band_count() > usize::from(u8::MAX) {
            return Err(malformed("the bands do not deepen from the ground"));
        }
        if self
            .blocks
            .block_count()
            .checked_mul(self.pieces_per_block())
            .is_none()
        {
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

    /// A block's surface and each of its bands.
    pub(super) fn pieces_per_block(&self) -> usize {
        1 + self.band_count()
    }

    /// How many pieces the planet's ground has, of a layout that passed [`Self::validate`].
    pub(super) fn piece_count(&self) -> usize {
        self.blocks.block_count() * self.pieces_per_block()
    }

    pub(super) fn encode(&self, into: &mut Vec<u8>) -> io::Result<()> {
        self.blocks.encode(into);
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
        let blocks = BlockLayout::decode(from)?;
        let recorded_traits = RecordedTraits::from_byte(from.u8()?);
        let band_tops_m = (0..from.u8()?)
            .map(|_| from.f32())
            .collect::<io::Result<_>>()?;
        let names = Arc::new(NameTable::decode(from)?);
        GroundLayout {
            blocks,
            band_tops_m,
            recorded_traits,
            names,
        }
        .validate()
    }
}
