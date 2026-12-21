//! Reading a planet's ground a block or a tile at a time.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use super::layout::{GroundLayout, SECTION_NAME, SURFACE_PIECE, bottom_depth_m};
use super::piece::{Band, Surface};
use crate::blocks::{BlockId, Tile};
use crate::bytes::{ByteReader, malformed};
use crate::columns::Columns;
use crate::cube::Face;
use crate::pieces::PieceLocation;
use crate::planet::{Header, PlanetReader, SectionKind};
use crate::read_at::{PositionedReader, ReadAt};

/// The bytes one kind of piece takes over the whole planet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PieceSizes {
    pub deflated_bytes: u64,
    pub inflated_bytes: u64,
}

/// How far down a tile is asked for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Depth {
    /// The surface alone and no strata.
    Surface,
    /// Any ice on the solid ground, and every stratum whose top lies less than this many
    /// metres under it: at nought or less, the ice alone.
    DownToM(f32),
    /// Every stratum.
    Full,
}

/// The cells of a tile that lie in one block, row by row.
#[derive(Clone, Debug, PartialEq)]
pub struct Patch {
    pub face: Face,
    /// The patch's first cell among its face's cells.
    pub first_row: u32,
    pub first_column: u32,
    pub row_count: u32,
    pub column_count: u32,
    pub surface: Surface,
    /// Each cell's column down to the depth asked for, none for the surface alone.
    pub columns: Option<Columns>,
}

/// A planet's ground open for reading. It holds where every piece lies and nothing else, and
/// every read is through a shared reference, so many threads read at once.
///
/// It is opened from what is read at an offset and not from an open
/// [`PlanetReader`], which reads in order through an exclusive reference and so cannot be
/// shared between threads. A caller that wants a planet's fields as well opens the file once
/// more for those.
pub struct GroundReader<R> {
    pub(super) from: R,
    header: Header,
    pub(super) layout: GroundLayout,
    pub(super) piece_locations: Vec<PieceLocation>,
}

impl<R: ReadAt> GroundReader<R> {
    /// Opens a planet's ground, reading where its pieces lie and none of them, refusing a
    /// planet without ground.
    pub fn open(from: R) -> io::Result<Self> {
        let planet = PlanetReader::open(PositionedReader::at_start(&from)?)?;
        let entry = planet
            .entry(SECTION_NAME)
            .filter(|entry| entry.kind == SectionKind::Ground)
            .ok_or_else(|| malformed("a planet without ground"))?;
        let mut description = ByteReader(entry.description());
        let layout = GroundLayout::decode(&mut description)?;
        let cells = layout.blocks.cells_per_block();
        let fits_piece = |piece: usize, inflated_len: u32| match piece % layout.pieces_per_block() {
            SURFACE_PIECE => inflated_len as usize == Surface::encoded_len(cells),
            _ => u64::from(inflated_len) <= Band::max_encoded_len(cells),
        };
        let piece_locations = PieceLocation::decode_all(
            &mut description,
            layout.piece_count(),
            entry.offset(),
            entry.deflated_len,
            fits_piece,
        )?;
        let header = planet.header.clone();
        Ok(GroundReader {
            from,
            header,
            layout,
            piece_locations,
        })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn layout(&self) -> &GroundLayout {
        &self.layout
    }

    /// The bytes every block's surface takes together, then the same for each band after it.
    pub fn piece_sizes(&self) -> Vec<PieceSizes> {
        let mut sizes = vec![PieceSizes::default(); self.layout.pieces_per_block()];
        for (index, piece) in self.piece_locations.iter().enumerate() {
            let sizes = &mut sizes[index % self.layout.pieces_per_block()];
            sizes.deflated_bytes += u64::from(piece.deflated_len);
            sizes.inflated_bytes += u64::from(piece.inflated_len);
        }
        sizes
    }

    /// A block's surface.
    pub fn read_surface(&self, block: BlockId) -> io::Result<Surface> {
        let piece = self.piece_location(block, SURFACE_PIECE)?;
        Surface::decode(
            self.layout.blocks.cells_per_block(),
            &piece.inflate(&self.from)?,
        )
    }

    /// Whether a block has no strata in a band nor in any deeper, said without inflating
    /// anything.
    pub fn is_empty_from_band(&self, block: BlockId, band: usize) -> io::Result<bool> {
        self.band_location(block, band)
            .map(|piece| piece.inflated_len == 0)
    }

    /// A block's strata in one band, the first band being nought.
    pub fn read_band(&self, block: BlockId, band: usize) -> io::Result<Band> {
        let piece = self.band_location(block, band)?;
        if piece.inflated_len == 0 {
            return Ok(Band::of_empty_columns(&self.layout));
        }
        Band::decode(&self.layout, band == 0, &piece.inflate(&self.from)?)
    }

    /// A block's cells down to a depth: its surface, and unless only that is asked for, each
    /// cell's column joined from the bands that reach the depth.
    pub fn read_block(&self, block: BlockId, depth: Depth) -> io::Result<Patch> {
        let surface = self.read_surface(block)?;
        let (band_count, down_to_m) = match depth {
            Depth::Surface => (0, None),
            Depth::DownToM(depth_m) if depth_m.is_nan() => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a depth that is not a number",
                ));
            }
            Depth::DownToM(depth_m) => (self.layout.band_count_above(depth_m), Some(depth_m)),
            Depth::Full => (self.layout.band_count(), None),
        };
        let mut bands = Vec::with_capacity(band_count);
        for band in 0..band_count {
            if band > 0 && self.is_empty_from_band(block, band)? {
                continue;
            }
            bands.push(self.read_band(block, band)?);
        }
        let columns = (!bands.is_empty())
            .then(|| self.join_bands(bands, down_to_m))
            .transpose()?;
        let side = self.layout.blocks.block_side;
        Ok(Patch {
            face: block.face,
            first_row: block.row * side,
            first_column: block.column * side,
            row_count: side,
            column_count: side,
            surface,
            columns,
        })
    }

    /// A tile's cells down to a depth, handed to `on_patch` a block at a time, in the blocks'
    /// order. A tile no larger than a block is one patch cropped from its block.
    pub fn read_tile(
        &self,
        tile: Tile,
        depth: Depth,
        mut on_patch: impl FnMut(Patch) -> io::Result<()>,
    ) -> io::Result<()> {
        for part in self.layout.blocks.tile_parts(tile)? {
            let patch = self.read_block(part.block, depth)?;
            on_patch(crop_patch(patch, part.rows, part.columns)?)?;
        }
        Ok(())
    }

    fn band_location(&self, block: BlockId, band: usize) -> io::Result<PieceLocation> {
        if band >= self.layout.band_count() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a band the planet does not have",
            ));
        }
        self.piece_location(block, SURFACE_PIECE + 1 + band)
    }

    fn piece_location(&self, block: BlockId, piece: usize) -> io::Result<PieceLocation> {
        Ok(self.piece_locations
            [self.layout.blocks.block_index(block)? * self.layout.pieces_per_block() + piece])
    }

    /// Each cell's column from the bands' strata one after another, stopping where a stratum's
    /// top lies as deep as `down_to_m` under the solid ground. The first band is the planet's
    /// first, which holds the ice and the columns' own state.
    fn join_bands(&self, mut bands: Vec<Band>, down_to_m: Option<f32>) -> io::Result<Columns> {
        if down_to_m.is_none() && bands.len() == 1 {
            return Ok(bands.remove(0).columns);
        }
        let cells = self.layout.blocks.cells_per_block();
        let mut columns = Columns::new(Arc::clone(&self.layout.names), self.layout.recorded_traits);
        columns.reserve(
            cells,
            bands.iter().map(|band| band.columns.strata_len()).sum(),
        );
        for cell in 0..cells {
            let top = bands[0].columns.column(cell);
            let mut ice_left = top.ice_strata_count();
            let mut top_depth_m = 0.0f32;
            'bands: for band in &bands {
                let source = &band.columns;
                let strata = source.column(cell).strata_range();
                for index in strata.clone() {
                    if ice_left > 0 {
                        ice_left -= 1;
                        continue;
                    }
                    if down_to_m.is_some_and(|down_to_m| top_depth_m >= down_to_m) {
                        columns.extend_strata(source, strata.start..index);
                        break 'bands;
                    }
                    top_depth_m = bottom_depth_m(top_depth_m, source.thicknesses_m()[index]);
                }
                columns.extend_strata(source, strata);
            }
            columns.end_column(top.state())?;
        }
        Ok(columns)
    }
}

/// The cells of a patch in these rows and columns of its face.
fn crop_patch(patch: Patch, rows: Range<u32>, columns: Range<u32>) -> io::Result<Patch> {
    if rows.len() as u32 == patch.row_count && columns.len() as u32 == patch.column_count {
        return Ok(patch);
    }
    let cells = || {
        rows.clone().flat_map(|row| {
            columns.clone().map(move |column| {
                ((row - patch.first_row) * patch.column_count + column - patch.first_column)
                    as usize
            })
        })
    };
    let surface = Surface {
        elevation_m: cells()
            .map(|cell| patch.surface.elevation_m[cell])
            .collect(),
        ice_depth_m: cells()
            .map(|cell| patch.surface.ice_depth_m[cell])
            .collect(),
        is_sea: cells().map(|cell| patch.surface.is_sea[cell]).collect(),
    };
    let cropped_columns = match &patch.columns {
        None => None,
        Some(whole) => {
            let mut cropped = Columns::new(Arc::clone(whole.names()), whole.recorded_traits());
            for cell in cells() {
                let column = whole.column(cell);
                cropped.extend_strata(whole, column.strata_range());
                cropped.end_column(column.state())?;
            }
            Some(cropped)
        }
    };
    Ok(Patch {
        face: patch.face,
        first_row: rows.start,
        first_column: columns.start,
        row_count: rows.len() as u32,
        column_count: columns.len() as u32,
        surface,
        columns: cropped_columns,
    })
}
