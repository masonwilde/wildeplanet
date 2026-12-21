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
use crate::planet::{Header, PlanetWriter};
use crate::read_at::{LockedSeekReader, ReadAt};

/// Where the sea stands, in metres. Elevations are counted from the sea, so it stands at nought
/// on every planet, and a sea cell is sea wherever its ground lies under this.
pub const SEA_LEVEL_M: i16 = 0;

/// A planet's elevation, sea and columns on one grid.
#[derive(Clone, Debug, PartialEq)]
pub struct PlanetGround {
    pub header: Header,
    layout: GroundLayout,
    elevation_m: Vec<i16>,
    is_sea: Vec<bool>,
    columns: Columns,
}

impl PlanetGround {
    /// A planet laid out so, of these elevations and sea cells over these columns, refusing
    /// any that does not hold one for every cell of the grid, and columns numbered by other
    /// names or recording other traits than the layout's.
    pub fn new(
        header: Header,
        layout: GroundLayout,
        elevation_m: Vec<i16>,
        is_sea: Vec<bool>,
        columns: Columns,
    ) -> io::Result<PlanetGround> {
        let cells = layout.grid().sample_count();
        if elevation_m.len() != cells || is_sea.len() != cells || columns.len() != cells {
            return Err(malformed(
                "a planet's elevations, sea and columns are not one a cell of its grid",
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
            is_sea,
            columns,
        })
    }

    /// A planet from how high its solid ground stands at each sample, in whole metres, which
    /// samples the sea covers, and what each sample's column holds from its top down. A
    /// column's top is its ice's where ice lies on it.
    pub fn from_solid_elevations(
        header: Header,
        grid: CubeGrid,
        recorded_traits: RecordedTraits,
        solid_elevation_m: &[i16],
        is_sea: Vec<bool>,
        mut column_under: impl FnMut(usize) -> (ColumnState, Vec<Stratum>),
    ) -> io::Result<PlanetGround> {
        let layout = GroundLayout::new(grid, recorded_traits);
        let mut columns = Columns::new(Arc::clone(&layout.names), recorded_traits);
        let mut elevation_m = Vec::with_capacity(solid_elevation_m.len());
        for (sample, &solid_elevation_m) in solid_elevation_m.iter().enumerate() {
            let (state, strata) = column_under(sample);
            columns.push(state, &strata)?;
            let whole_ice_depth_m = columns.column(sample).whole_ice_depth_m();
            elevation_m.push(top_elevation_m(solid_elevation_m, whole_ice_depth_m));
        }
        PlanetGround::new(header, layout, elevation_m, is_sea, columns)
    }

    /// The same ground cut into other blocks and bands, refusing a layout of another grid,
    /// other names or other recorded traits.
    pub fn with_layout(self, layout: GroundLayout) -> io::Result<PlanetGround> {
        PlanetGround::new(
            self.header,
            layout,
            self.elevation_m,
            self.is_sea,
            self.columns,
        )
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
            block.push_column(
                self.elevation_m[sample],
                self.is_sea[sample],
                self.columns.column(sample),
            )?;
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
        let mut is_sea = Vec::with_capacity(layout.grid().sample_count());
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
                    is_sea.push(patch.surface.is_sea[cell]);
                    columns.extend_strata(block_columns, block_columns.column(cell).strata_range());
                    columns.end_column(block_columns.column(cell).state())?;
                }
            }
        }
        PlanetGround::new(
            reader.header().clone(),
            layout,
            elevation_m,
            is_sea,
            columns,
        )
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
        let read_block = |_: &mut (), taken: &&[SampledCell]| -> io::Result<SampledBlock> {
            let patch = reader.read_block(taken[0].block, Depth::Full)?;
            let block_columns = patch
                .columns
                .as_ref()
                .expect("a block read whole has its columns");
            let mut sampled = SampledBlock {
                elevation_m: Vec::with_capacity(taken.len()),
                is_sea: Vec::with_capacity(taken.len()),
                columns: Columns::new(Arc::clone(&source.names), source.recorded_traits),
            };
            for taken in *taken {
                sampled
                    .elevation_m
                    .push(patch.surface.elevation_m[taken.cell]);
                sampled.is_sea.push(patch.surface.is_sea[taken.cell]);
                let column = block_columns.column(taken.cell);
                sampled
                    .columns
                    .extend_strata(block_columns, column.strata_range());
                sampled.columns.end_column(column.state())?;
            }
            Ok(sampled)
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
        let mut is_sea = Vec::with_capacity(grid.sample_count());
        let mut columns = Columns::new(Arc::clone(&layout.names), layout.recorded_traits);
        for (block, place) in place_of {
            let sampled = &blocks_taken[block];
            elevation_m.push(sampled.elevation_m[place]);
            is_sea.push(sampled.is_sea[place]);
            let column = sampled.columns.column(place);
            columns.extend_strata(&sampled.columns, column.strata_range());
            columns.end_column(column.state())?;
        }
        PlanetGround::new(
            reader.header().clone(),
            layout,
            elevation_m,
            is_sea,
            columns,
        )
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
    /// the ice's top where ice lies on it.
    pub fn elevation_m(&self, sample: usize) -> i16 {
        self.elevation_m[sample]
    }

    /// Whether the sea covers a sample: ground in it under nought is sea.
    pub fn is_sea(&self, sample: usize) -> bool {
        self.is_sea[sample]
    }

    /// How high a sample's solid ground stands: its elevation less the ice its column's top
    /// strata hold, which is not whole metres.
    pub fn solid_elevation_m(&self, sample: usize) -> f32 {
        f32::from(self.elevation_m(sample)) - self.columns.column(sample).ice_depth_m()
    }
}

/// One block's sampled cells, in the order they were taken.
struct SampledBlock {
    elevation_m: Vec<i16>,
    is_sea: Vec<bool>,
    columns: Columns,
}

/// How high a column's top stands in whole metres: its solid ground's height and the whole
/// metres of ice the surface stores for it, so that the top less that ice is the solid ground.
/// A top past what an `i16` holds is held to it, and only there is it not.
fn top_elevation_m(solid_elevation_m: i16, whole_ice_depth_m: u16) -> i16 {
    let top_m = i32::from(solid_elevation_m) + i32::from(whole_ice_depth_m);
    top_m.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;
    use crate::material::{Form, Material};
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

    /// Every how many samples one is marked sea, and every how many one carries ice, so that
    /// sea and dry ground, iced and bare, fall at every height.
    const SEA_EVERY: i16 = 3;
    const ICE_EVERY: i16 = 4;
    const ICE_THICKNESS_M: f32 = 30.0;

    fn solid_elevation_m(sample: i16) -> i16 {
        sample * STEP_M + LOWEST_M
    }

    fn glacier() -> Stratum {
        Stratum {
            material: Some(Material::ICE),
            form: Some(Form::Ice),
            thickness_m: Some(ICE_THICKNESS_M),
            ..Stratum::default()
        }
    }

    /// Ground stepping up from under nought to over it across the samples of a grid of two
    /// cells a side, limestone over a basement under all of it, some samples iced and some
    /// marked sea whatever their height.
    fn ground() -> PlanetGround {
        let solid_elevations_m: Vec<i16> = (0..SAMPLE_COUNT).map(solid_elevation_m).collect();
        let is_sea = (0..SAMPLE_COUNT)
            .map(|sample| sample % SEA_EVERY == 0)
            .collect();
        PlanetGround::from_solid_elevations(
            header(),
            CubeGrid::new(2),
            RecordedTraits::default(),
            &solid_elevations_m,
            is_sea,
            |sample| {
                let basement = Stratum {
                    material: Some(Material::GNEISS),
                    form: Some(Form::Solid),
                    ..Stratum::default()
                };
                let mut strata = vec![limestone(), basement];
                if sample as i16 % ICE_EVERY == 0 {
                    strata.insert(0, glacier());
                }
                (ColumnState::default(), strata)
            },
        )
        .unwrap()
    }

    #[test]
    fn a_columns_top_is_its_ice_where_it_has_ice_and_its_sea_is_what_the_writer_said() {
        let ground = ground();
        let mut low_dry_cells = 0;
        for sample in 0..SAMPLE_COUNT {
            let (solid_m, is_iced) = (solid_elevation_m(sample), sample % ICE_EVERY == 0);
            let is_sea = sample % SEA_EVERY == 0;
            let sample = sample as usize;
            assert_eq!(ground.solid_elevation_m(sample), f32::from(solid_m));
            let ice_m = if is_iced { ICE_THICKNESS_M as i16 } else { 0 };
            assert_eq!(ground.elevation_m(sample), solid_m + ice_m);
            assert_eq!(ground.is_sea(sample), is_sea, "sample {sample}");
            low_dry_cells += usize::from(solid_m < 0 && !is_sea);
        }
        assert!(low_dry_cells > 0, "no ground under nought is left dry");
    }

    #[test]
    fn a_top_less_its_whole_metres_of_ice_is_the_solid_ground_where_the_ice_ends_on_a_half() {
        const SOLID_UNDER_NOUGHT_M: i16 = -500;
        const ICE_ENDING_ON_A_HALF_M: f32 = 10.5;
        let ice = Stratum {
            thickness_m: Some(ICE_ENDING_ON_A_HALF_M),
            ..glacier()
        };
        let ground = PlanetGround::from_solid_elevations(
            header(),
            CubeGrid::new(2),
            RecordedTraits::default(),
            &[SOLID_UNDER_NOUGHT_M; SAMPLE_COUNT as usize],
            vec![false; SAMPLE_COUNT as usize],
            |_| (ColumnState::default(), vec![ice, limestone()]),
        )
        .unwrap();

        let whole_ice_depth_m = ground.columns().column(0).whole_ice_depth_m();

        assert_eq!(
            i32::from(ground.elevation_m(0)) - i32::from(whole_ice_depth_m),
            i32::from(SOLID_UNDER_NOUGHT_M)
        );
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
            solid_elevation_m.iter().map(|&m| m < 0).collect(),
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
                assert_eq!(sampled.is_sea(sample), whole.is_sea(source));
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
        assert!((0..SAMPLE_COUNT as usize).all(|sample| {
            read.elevation_m(sample) == ground.elevation_m(sample)
                && read.is_sea(sample) == ground.is_sea(sample)
        }));
        let coarser = GroundLayout::new(CubeGrid::new(1), RecordedTraits::default());
        assert!(ground.with_layout(coarser).is_err());
    }

    #[test]
    fn heights_and_columns_that_do_not_fit_the_layout_are_refused() {
        let ground = ground();
        let layout = ground.layout().clone();
        let cells = SAMPLE_COUNT as usize;
        let new = |layout: GroundLayout, elevations: usize, sea_cells: usize| {
            PlanetGround::new(
                header(),
                layout,
                vec![0; elevations],
                vec![false; sea_cells],
                ground.columns().clone(),
            )
        };
        assert!(new(layout.clone(), cells, cells).is_ok());
        assert!(new(layout.clone(), cells - 1, cells).is_err());
        assert!(new(layout.clone(), cells, cells - 1).is_err());
        let coarse = GroundLayout::new(CubeGrid::new(1), RecordedTraits::default());
        assert!(new(coarse, 6, 6).is_err());
        let other_traits = GroundLayout {
            recorded_traits: RecordedTraits {
                rust: true,
                ..RecordedTraits::default()
            },
            ..layout.clone()
        };
        assert!(new(other_traits, cells, cells).is_err());
        assert!(
            PlanetGround::from_solid_elevations(
                header(),
                layout.grid(),
                RecordedTraits::default(),
                &[0; 5],
                vec![false; 5],
                |_| (ColumnState::default(), Vec::new())
            )
            .is_err()
        );
    }
}
