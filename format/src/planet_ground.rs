//! A planet's whole ground held at once: how high the top of each column stands and what lies
//! under it, for every cell in grid order. A planet too large to hold is read a block or a tile
//! at a time through [`GroundReader`] and written through [`PlanetWriter::begin_ground`] instead.

use std::io::{self, Read, Seek, Write};
use std::sync::Arc;

use crate::blocks::{BlockId, SampledCell, sampled_cells};
use crate::bytes::malformed;
use crate::columns::{ColumnState, Columns, RecordedTraits, Stratum};
use crate::cube::{CubeGrid, Face};
use crate::deflate::{map_in_parallel, thread_count};
use crate::ground::{Block, Depth, GroundLayout, GroundReader};
use crate::material::{Form, Material};
use crate::planet::{Header, PlanetWriter};
use crate::read_at::{LockedSeekReader, ReadAt};

/// How high the sea stands that [`cover_with_sea`] covers ground with, in metres.
const SEA_LEVEL_M: i16 = 0;

/// A planet's elevation and columns on one grid.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanetGround {
    pub header: Header,
    layout: GroundLayout,
    elevation_m: Vec<i16>,
    columns: Columns,
}

/// Whether solid ground standing this high, in whole metres, lies under the sea
/// [`cover_with_sea`] covers it with.
pub fn is_under_sea(solid_elevation_m: i16) -> bool {
    solid_elevation_m < SEA_LEVEL_M
}

/// Covers a column whose solid ground stands this high, in whole metres, with a sea standing at
/// nought: ground under nought gets salt water up to nought as a stratum on top. Returns how
/// high the column's top then stands.
pub fn cover_with_sea(solid_elevation_m: i16, strata: &mut Vec<Stratum>) -> i16 {
    if is_under_sea(solid_elevation_m) {
        let depth_m = f32::from(SEA_LEVEL_M) - f32::from(solid_elevation_m);
        let sea = Stratum {
            material: Some(Material::SALT_WATER),
            form: Some(Form::Liquid),
            thickness_m: Some(depth_m),
            ..Stratum::default()
        };
        strata.insert(0, sea);
    }
    solid_elevation_m.max(SEA_LEVEL_M)
}

impl PlanetGround {
    /// A planet laid out so, of these elevations over these columns, refusing either that does
    /// not hold one for every cell of the grid, and columns numbered by other names or
    /// recording other traits than the layout's.
    pub fn new(
        header: Header,
        layout: GroundLayout,
        elevation_m: Vec<i16>,
        columns: Columns,
    ) -> io::Result<PlanetGround> {
        let cells = layout.grid().sample_count();
        if elevation_m.len() != cells || columns.len() != cells {
            return Err(malformed(
                "a planet's elevations and columns are not one a cell of its grid",
            ));
        }
        if !layout.accepts(&columns) {
            return Err(malformed(
                "a planet's columns are numbered by other names or record other traits than its layout's",
            ));
        }
        Ok(PlanetGround {
            header,
            layout,
            elevation_m,
            columns,
        })
    }

    /// A planet whose sea stands at nought, from how high its solid ground stands at each
    /// sample, in whole metres, and what each sample's column holds from that ground down. Ground
    /// under nought is covered by salt water up to nought, a stratum on top of its column, and
    /// the column's top is then the sea's.
    pub fn from_solid_elevations(
        header: Header,
        grid: CubeGrid,
        recorded_traits: RecordedTraits,
        solid_elevation_m: &[i16],
        mut column_under: impl FnMut(usize) -> (ColumnState, Vec<Stratum>),
    ) -> io::Result<PlanetGround> {
        let layout = GroundLayout::new(grid, recorded_traits);
        let mut columns = Columns::new(Arc::clone(&layout.names), recorded_traits);
        let mut elevation_m = Vec::with_capacity(solid_elevation_m.len());
        for (sample, &solid_elevation_m) in solid_elevation_m.iter().enumerate() {
            let (state, mut strata) = column_under(sample);
            elevation_m.push(cover_with_sea(solid_elevation_m, &mut strata));
            columns.push(state, &strata)?;
        }
        PlanetGround::new(header, layout, elevation_m, columns)
    }

    /// The same ground cut into other blocks and bands, refusing a layout of another grid,
    /// other names or other recorded traits.
    pub fn with_layout(self, layout: GroundLayout) -> io::Result<PlanetGround> {
        PlanetGround::new(self.header, layout, self.elevation_m, self.columns)
    }

    /// Writes the planet as a file of its ground alone, its blocks deflated across cores.
    pub fn write(&self, to: impl Write) -> io::Result<()> {
        let mut writer = PlanetWriter::begin(to, &self.header)?;
        let mut ground = writer.begin_ground(self.layout.clone())?;
        ground.write_every_block(|id, block| self.fill_block(id, block))?;
        ground.finish()?;
        writer.finish().map(drop)
    }

    /// Pushes the cells of one of the planet's blocks into a block of no cells.
    fn fill_block(&self, id: BlockId, block: &mut Block) -> io::Result<()> {
        for (row, column) in self.layout.blocks.block_cells(id) {
            let sample = self.layout.grid().sample_index(id.face, row, column);
            block.push_column(self.elevation_m[sample], self.columns.column(sample))?;
        }
        Ok(())
    }

    /// Reads a planet's whole ground, refusing a planet without any.
    pub fn read(from: impl Read + Seek) -> io::Result<PlanetGround> {
        PlanetGround::read_at(LockedSeekReader::new(from))
    }

    /// Reads a planet's whole ground from what is read by place.
    pub fn read_at(from: impl ReadAt) -> io::Result<PlanetGround> {
        let reader = GroundReader::open(from)?;
        let layout = reader.layout().clone();
        let patches = layout
            .blocks
            .block_ids()
            .map(|block| reader.read_block(block, Depth::Full))
            .collect::<io::Result<Vec<_>>>()?;
        let cells_per_side = layout.grid().cells_per_side();
        let mut elevation_m = Vec::with_capacity(layout.grid().sample_count());
        let mut columns = Columns::new(Arc::clone(&layout.names), layout.recorded_traits);
        columns.reserve(
            layout.grid().sample_count(),
            patches
                .iter()
                .filter_map(|patch| patch.columns.as_ref())
                .map(Columns::strata_len)
                .sum(),
        );
        for face in Face::ALL {
            for row in 0..cells_per_side {
                for column in 0..cells_per_side {
                    let (block, cell) = layout.blocks.block_and_cell_index(face, row, column);
                    let patch = &patches[layout.blocks.block_index(block)?];
                    let block_columns = patch
                        .columns
                        .as_ref()
                        .expect("a block read whole has its columns");
                    elevation_m.push(patch.surface.elevation_m[cell]);
                    columns.extend_strata(block_columns, block_columns.column(cell).strata_range());
                    columns.end_column(block_columns.column(cell).state())?;
                }
            }
        }
        PlanetGround::new(reader.header().clone(), layout, elevation_m, columns)
    }

    /// Reads a planet's ground onto a grid of `cells_per_side`, or onto its own where that is
    /// no wider: each cell takes the planet's elevation and column at the cell's middle, a
    /// real column and no blend of several.
    ///
    /// It holds a block a thread and the columns taken, never the planet, so a planet too
    /// large to hold is looked at this way. Every block a cell's middle falls in is inflated
    /// whole, which for a grid as wide as the planet's blocks are many is every block.
    pub fn read_sampled(from: impl ReadAt + Sync, cells_per_side: u32) -> io::Result<PlanetGround> {
        let reader = GroundReader::open(from)?;
        let source = reader.layout();
        let (grid, taken) = sampled_cells(source.blocks, cells_per_side)?;
        let taken_by_block: Vec<&[SampledCell]> = taken
            .chunk_by(|one, next| one.block_index == next.block_index)
            .collect();
        let read_block = |_: &mut (), taken: &&[SampledCell]| -> io::Result<(Vec<i16>, Columns)> {
            let patch = reader.read_block(taken[0].block, Depth::Full)?;
            let block_columns = patch
                .columns
                .as_ref()
                .expect("a block read whole has its columns");
            let mut elevation_m = Vec::with_capacity(taken.len());
            let mut columns = Columns::new(Arc::clone(&source.names), source.recorded_traits);
            for taken in *taken {
                elevation_m.push(patch.surface.elevation_m[taken.cell]);
                let column = block_columns.column(taken.cell);
                columns.extend_strata(block_columns, column.strata_range());
                columns.end_column(column.state())?;
            }
            Ok((elevation_m, columns))
        };
        let blocks_taken = map_in_parallel(&taken_by_block, thread_count(), || (), read_block)
            .into_iter()
            .collect::<io::Result<Vec<_>>>()?;

        let mut place_of = vec![(0, 0); grid.sample_count()];
        for (block, taken) in taken_by_block.iter().enumerate() {
            for (place, taken) in taken.iter().enumerate() {
                place_of[taken.sample] = (block, place);
            }
        }
        let layout = GroundLayout {
            names: Arc::clone(&source.names),
            ..GroundLayout::new(grid, source.recorded_traits)
        };
        let mut elevation_m = Vec::with_capacity(grid.sample_count());
        let mut columns = Columns::new(Arc::clone(&layout.names), layout.recorded_traits);
        for (block, place) in place_of {
            let (block_elevation_m, block_columns) = &blocks_taken[block];
            elevation_m.push(block_elevation_m[place]);
            let column = block_columns.column(place);
            columns.extend_strata(block_columns, column.strata_range());
            columns.end_column(column.state())?;
        }
        PlanetGround::new(reader.header().clone(), layout, elevation_m, columns)
    }

    pub fn grid(&self) -> CubeGrid {
        self.layout.grid()
    }

    pub fn layout(&self) -> &GroundLayout {
        &self.layout
    }

    /// Every cell's column, in grid order.
    pub fn columns(&self) -> &Columns {
        &self.columns
    }

    /// How high the top of a sample's column stands in whole metres, as the file stores it:
    /// the water's surface over a sea or a lake.
    pub fn elevation_m(&self, sample: usize) -> i16 {
        self.elevation_m[sample]
    }

    /// How high a sample's solid ground stands: its elevation less the water and ice its
    /// column's top strata hold, which are not whole metres.
    pub fn solid_elevation_m(&self, sample: usize) -> f32 {
        f32::from(self.elevation_m(sample)) - self.columns.column(sample).water_depth_m()
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::planet::tests::header;

    const SAMPLE_COUNT: i16 = 24;
    const STEP_M: i16 = 25;
    const LOWEST_M: i16 = -300;

    fn limestone() -> Stratum {
        Stratum {
            material: Some(Material::LIMESTONE),
            form: Some(Form::Solid),
            thickness_m: Some(150.0),
            ..Stratum::default()
        }
    }

    /// Ground stepping up from under the sea to over it across the samples of a grid of two
    /// cells a side, limestone over a basement under all of it.
    fn ground() -> PlanetGround {
        let solid_elevation_m: Vec<i16> = (0..SAMPLE_COUNT)
            .map(|sample| sample * STEP_M + LOWEST_M)
            .collect();
        PlanetGround::from_solid_elevations(
            header(),
            CubeGrid::new(2),
            RecordedTraits::default(),
            &solid_elevation_m,
            |_| {
                let basement = Stratum {
                    material: Some(Material::GNEISS),
                    form: Some(Form::Solid),
                    ..Stratum::default()
                };
                (ColumnState::default(), vec![limestone(), basement])
            },
        )
        .unwrap()
    }

    #[test]
    fn ground_under_nought_lies_under_as_much_salt_water_and_ground_over_it_under_none() {
        let ground = ground();
        let (mut under_sea, mut over_it) = (0, 0);
        for sample in 0..SAMPLE_COUNT {
            let solid_elevation_m = sample * STEP_M + LOWEST_M;
            let sample = sample as usize;
            let has_sea = solid_elevation_m < 0;
            *if has_sea {
                &mut under_sea
            } else {
                &mut over_it
            } += 1;
            assert_eq!(
                ground.solid_elevation_m(sample),
                f32::from(solid_elevation_m)
            );
            assert_eq!(ground.elevation_m(sample), solid_elevation_m.max(0));
            let top = ground.columns().column(sample).stratum(0);
            assert_eq!(
                top.material == Some(Material::SALT_WATER),
                has_sea,
                "sample {sample}"
            );
            let ground_under = ground
                .columns()
                .column(sample)
                .stratum(usize::from(has_sea));
            assert_eq!(ground_under, limestone(), "sample {sample}");
        }
        assert!(under_sea > 0 && over_it > 0);
    }

    #[test]
    fn a_planet_reads_back_the_same_through_every_reader() {
        let ground = ground();
        let mut bytes = Vec::new();
        ground.write(&mut bytes).unwrap();
        assert_eq!(PlanetGround::read(Cursor::new(&bytes)).unwrap(), ground);
        assert_eq!(PlanetGround::read_at(bytes).unwrap(), ground);
    }

    /// Ground of eight cells a side in blocks of four, no two cells standing as high.
    fn ground_in_several_blocks() -> PlanetGround {
        const CELLS_PER_SIDE: u32 = 8;
        const BLOCK_SIDE: u32 = 4;
        let grid = CubeGrid::new(CELLS_PER_SIDE);
        let solid_elevation_m: Vec<i16> = (0..grid.sample_count() as i16)
            .map(|sample| sample - LOWEST_M.abs())
            .collect();
        let ground = PlanetGround::from_solid_elevations(
            header(),
            grid,
            RecordedTraits::default(),
            &solid_elevation_m,
            |_| (ColumnState::default(), vec![limestone()]),
        )
        .unwrap();
        let layout = GroundLayout::new(grid, RecordedTraits::default()).with_block_side(BLOCK_SIDE);
        ground.with_layout(layout).unwrap()
    }

    #[test]
    fn a_sampled_cell_holds_the_planets_own_ground_at_its_middle() {
        let whole = ground_in_several_blocks();
        let mut bytes = Vec::new();
        whole.write(&mut bytes).unwrap();
        for cells_per_side in [1, 2, 8] {
            let sampled = PlanetGround::read_sampled(bytes.clone(), cells_per_side).unwrap();
            let grid = sampled.grid();
            assert_eq!(grid, CubeGrid::new(cells_per_side));
            for sample in 0..grid.sample_count() {
                let (face, row, column) = grid.sample_at(sample);
                let middle = grid.sample_direction(face, row, column);
                let (face, row, column) = whole.grid().sample_containing(middle);
                let source = whole.grid().sample_index(face, row, column);
                assert_eq!(sampled.elevation_m(sample), whole.elevation_m(source));
                let strata = |ground: &PlanetGround, sample: usize| {
                    ground.columns().column(sample).strata().collect::<Vec<_>>()
                };
                assert_eq!(strata(&sampled, sample), strata(&whole, source));
            }
        }
    }

    #[test]
    fn a_planet_sampled_wider_than_it_is_keeps_its_own_width() {
        let whole = ground_in_several_blocks();
        let mut bytes = Vec::new();
        whole.write(&mut bytes).unwrap();
        let sampled = PlanetGround::read_sampled(bytes, 64).unwrap();
        assert_eq!(sampled.grid(), whole.grid());
    }

    #[test]
    fn a_planet_is_the_same_bytes_each_time_it_is_written() {
        let ground = ground();
        let (mut once, mut again) = (Vec::new(), Vec::new());
        ground.write(&mut once).unwrap();
        ground.write(&mut again).unwrap();
        assert!(once == again);
    }

    #[test]
    fn a_planet_cut_into_other_blocks_and_bands_holds_the_same_ground() {
        let ground = ground();
        let other = GroundLayout {
            band_tops_m: vec![10.0, 200.0],
            ..ground.layout().clone().with_block_side(1)
        };
        let recut = ground.clone().with_layout(other.clone()).unwrap();
        let mut bytes = Vec::new();
        recut.write(&mut bytes).unwrap();
        let read = PlanetGround::read_at(bytes).unwrap();
        assert_eq!(read.layout(), &other);
        assert_eq!(read.columns(), ground.columns());
        assert!(
            (0..SAMPLE_COUNT as usize)
                .all(|sample| read.elevation_m(sample) == ground.elevation_m(sample))
        );
        let coarser = GroundLayout::new(CubeGrid::new(1), RecordedTraits::default());
        assert!(ground.with_layout(coarser).is_err());
    }

    #[test]
    fn heights_and_columns_that_do_not_fit_the_layout_are_refused() {
        let ground = ground();
        let layout = ground.layout().clone();
        assert!(
            PlanetGround::new(
                header(),
                layout.clone(),
                vec![0; 23],
                ground.columns().clone()
            )
            .is_err()
        );
        let coarse = GroundLayout::new(CubeGrid::new(1), RecordedTraits::default());
        assert!(PlanetGround::new(header(), coarse, vec![0; 6], ground.columns().clone()).is_err());
        let other_traits = GroundLayout {
            recorded_traits: RecordedTraits {
                rust: true,
                ..RecordedTraits::default()
            },
            ..layout.clone()
        };
        assert!(
            PlanetGround::new(
                header(),
                other_traits,
                vec![0; SAMPLE_COUNT as usize],
                ground.columns().clone()
            )
            .is_err()
        );
        assert!(
            PlanetGround::from_solid_elevations(
                header(),
                layout.grid(),
                RecordedTraits::default(),
                &[0; 5],
                |_| (ColumnState::default(), Vec::new())
            )
            .is_err()
        );
    }
}
