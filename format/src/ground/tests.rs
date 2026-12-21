use std::io::{self, Cursor};
use std::ops::Range;
use std::sync::Mutex;

use super::layout::SURFACE_PIECE;
use super::*;
use crate::blocks::{BlockId, DEFAULT_BLOCK_SIDE, MAX_BLOCK_SIDE, Tile};
use crate::columns::tests::{basement, bent, folded_limestone, ice_sheet, recorded_traits, soil};
use crate::columns::{ColumnState, NameTable, RecordedTraits, Stratum};
use crate::cube::{CubeGrid, Face};
use crate::material::{Form, Material};
use crate::pieces::PIECE_LENGTHS_BYTES;
use crate::planet::tests::{assert_refused, header};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};
use crate::read_at::{LockedSeekReader, ReadAt};

const CELLS_PER_SIDE: u32 = 8;
const BLOCK_SIDE: u32 = 4;
const CELLS_PER_BLOCK: usize = (BLOCK_SIDE * BLOCK_SIDE) as usize;
const ICE_SHEET_DEPTH_M: u16 = 3_800;
/// Every how many samples one is iced, and every how many one is sea, so the two fall apart.
const ICE_EVERY: usize = 3;
const SEA_EVERY: usize = 5;
const SOIL_THICKNESS_M: f32 = 0.02;

/// How high a cell's top stands, its own state and its strata from the top down.
type Cell = (i16, ColumnState, Vec<Stratum>);

/// A grid of eight cells a face side in blocks of four, its strata cut at 100 m.
fn layout() -> GroundLayout {
    GroundLayout::new(CubeGrid::new(CELLS_PER_SIDE), recorded_traits()).with_block_side(BLOCK_SIDE)
}

fn sandstone(thickness_m: Option<f32>) -> Stratum {
    Stratum {
        material: Some(Material::SANDSTONE),
        form: Some(Form::Solid),
        thickness_m,
        ..Stratum::default()
    }
}

/// From 10 m to 160 m, both thinner and thicker than the first band in every block.
fn sandstone_thickness_m(sample: usize) -> f32 {
    (sample % 16 + 1) as f32 * 10.0
}

/// Whether a cell is sea: some are, whatever their height.
fn is_sea_cell(layout: &GroundLayout, face: Face, row: u32, column: u32) -> bool {
    layout.grid().sample_index(face, row, column) % SEA_EVERY == 0
}

/// What a cell holds, unlike from cell to cell: an ice sheet over some, soil over all, then
/// sandstone, folded limestone and a basement.
fn cell(layout: &GroundLayout, face: Face, row: u32, column: u32) -> Cell {
    let sample = layout.grid().sample_index(face, row, column);
    let mut strata = vec![
        soil(),
        sandstone(Some(sandstone_thickness_m(sample))),
        folded_limestone(),
        basement(),
    ];
    if sample % ICE_EVERY == 0 {
        strata.insert(0, ice_sheet());
    }
    (
        sample as i16 - 100,
        if sample % 2 == 0 {
            bent()
        } else {
            ColumnState::default()
        },
        strata,
    )
}

fn build_block(
    layout: &GroundLayout,
    block: BlockId,
    cell: impl Fn(&GroundLayout, Face, u32, u32) -> Cell,
) -> Block {
    let mut built = Block::new(layout);
    for (row, column) in layout.blocks.block_cells(block) {
        let (elevation_m, state, strata) = cell(layout, block.face, row, column);
        let is_sea = is_sea_cell(layout, block.face, row, column);
        built.push(elevation_m, is_sea, state, &strata).unwrap();
    }
    built
}

fn write_ground(
    layout: &GroundLayout,
    cell: impl Fn(&GroundLayout, Face, u32, u32) -> Cell + Sync,
) -> Vec<u8> {
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    let mut ground = writer.begin_ground(layout.clone()).unwrap();
    ground
        .write_every_block(|id, block| {
            for (row, column) in layout.blocks.block_cells(id) {
                let (elevation_m, state, strata) = cell(layout, id.face, row, column);
                let is_sea = is_sea_cell(layout, id.face, row, column);
                block.push(elevation_m, is_sea, state, &strata)?;
            }
            Ok(())
        })
        .unwrap();
    ground.finish().unwrap();
    writer.finish().unwrap()
}

/// A cell as a reader hands it back, with its place on its face.
struct ReadCell {
    row: u32,
    column: u32,
    elevation_m: i16,
    ice_depth_m: u16,
    is_sea: bool,
    strata: Option<Vec<Stratum>>,
    state: ColumnState,
}

/// Every cell of a tile, gathered from its patches.
fn read_tile<R: ReadAt>(reader: &GroundReader<R>, tile: Tile, depth: Depth) -> Vec<ReadCell> {
    let mut cells = Vec::new();
    reader
        .read_tile(tile, depth, |patch| {
            for index in 0..(patch.row_count * patch.column_count) as usize {
                let column = patch.columns.as_ref().map(|columns| columns.column(index));
                cells.push(ReadCell {
                    row: patch.first_row + index as u32 / patch.column_count,
                    column: patch.first_column + index as u32 % patch.column_count,
                    elevation_m: patch.surface.elevation_m[index],
                    ice_depth_m: patch.surface.ice_depth_m[index],
                    is_sea: patch.surface.is_sea[index],
                    strata: column.map(|column| column.strata().collect()),
                    state: column.map(|column| column.state()).unwrap_or_default(),
                });
            }
            Ok(())
        })
        .unwrap();
    cells
}

fn whole_face(face: Face) -> Tile {
    Tile {
        face,
        level: CELLS_PER_SIDE.trailing_zeros(),
        row: 0,
        column: 0,
    }
}

fn strata_of(band: &Band, cell: usize) -> Vec<Stratum> {
    band.columns.column(cell).strata().collect()
}

#[test]
fn a_planet_written_in_blocks_reads_back_cell_for_cell() {
    let layout = layout();
    let reader = GroundReader::open(write_ground(&layout, cell)).unwrap();
    assert_eq!((reader.header(), reader.layout()), (&header(), &layout));
    for face in Face::ALL {
        let cells = read_tile(&reader, whole_face(face), Depth::Full);
        assert_eq!(cells.len(), (CELLS_PER_SIDE * CELLS_PER_SIDE) as usize);
        for read in cells {
            let (elevation_m, state, strata) = cell(&layout, face, read.row, read.column);
            assert_eq!(
                read.ice_depth_m,
                if strata[0] == ice_sheet() {
                    ICE_SHEET_DEPTH_M
                } else {
                    0
                }
            );
            assert_eq!(
                read.is_sea,
                is_sea_cell(&layout, face, read.row, read.column)
            );
            assert_eq!(
                (read.elevation_m, read.state, read.strata),
                (elevation_m, state, Some(strata)),
                "{face:?} {} {}",
                read.row,
                read.column
            );
        }
    }
}

#[test]
fn a_stratum_lies_whole_in_the_band_its_top_falls_in_and_ice_does_not_count() {
    let layout = layout();
    let reader = GroundReader::open(write_ground(&layout, cell)).unwrap();
    let (mut limestone_in_first_band, mut limestone_under_it) = (0, 0);
    for block in layout.blocks.block_ids() {
        let (first_band, deep) = (
            reader.read_band(block, 0).unwrap(),
            reader.read_band(block, 1).unwrap(),
        );
        for (index, (row, column)) in layout.blocks.block_cells(block).enumerate() {
            let (_, state, strata) = cell(&layout, block.face, row, column);
            let ice = usize::from(strata[0] == ice_sheet());
            // Soil's top is at the ground and sandstone's just under it, so both are in the
            // first band however thick the sandstone. Limestone's top is under both.
            let limestone_top_m = SOIL_THICKNESS_M
                + sandstone_thickness_m(layout.grid().sample_index(block.face, row, column));
            let in_first_band = ice
                + if limestone_top_m < DEFAULT_FIRST_BAND_DEPTH_M {
                    3
                } else {
                    2
                };
            *if limestone_top_m < DEFAULT_FIRST_BAND_DEPTH_M {
                &mut limestone_in_first_band
            } else {
                &mut limestone_under_it
            } += 1;
            assert_eq!(
                strata_of(&first_band, index),
                strata[..in_first_band],
                "cell {index}"
            );
            assert_eq!(first_band.columns.column(index).state(), state);
            assert_eq!(strata_of(&deep, index), strata[in_first_band..]);
            assert_eq!(deep.columns.column(index).state(), ColumnState::default());
            assert!(first_band.has_deeper_strata[index] && !deep.has_deeper_strata[index]);
        }
    }
    assert!(
        limestone_in_first_band > 0 && limestone_under_it > 0,
        "{limestone_in_first_band} cells with limestone in the first band and {limestone_under_it} with it under"
    );
}

const MIDDLE_BAND_TOP_M: f32 = 100.0;
const DEEP_BAND_TOP_M: f32 = 1_000.0;

fn three_bands() -> GroundLayout {
    GroundLayout {
        band_tops_m: vec![MIDDLE_BAND_TOP_M, DEEP_BAND_TOP_M],
        ..layout()
    }
}

/// An ice sheet over beds whose tops lie exactly on the tops of the middle and the deep band.
fn beds_on_the_band_tops() -> Vec<Stratum> {
    vec![
        ice_sheet(),
        sandstone(Some(MIDDLE_BAND_TOP_M)),
        sandstone(Some(DEEP_BAND_TOP_M - MIDDLE_BAND_TOP_M)),
        basement(),
    ]
}

/// A bed of thickness not known in the first band, and rock under it.
fn rock_under_a_bed_of_unknown_thickness() -> Vec<Stratum> {
    vec![soil(), sandstone(None), folded_limestone(), basement()]
}

#[test]
fn a_stratum_whose_top_is_on_a_bands_top_lies_in_that_band_and_not_above_that_depth() {
    let layout = three_bands();
    let reader = GroundReader::open(write_ground(&layout, |_, _, _, _| {
        (0, ColumnState::default(), beds_on_the_band_tops())
    }))
    .unwrap();
    let block = BlockId {
        face: Face::ALL[1],
        row: 1,
        column: 0,
    };
    let beds = beds_on_the_band_tops();
    let bands: Vec<Band> = (0..layout.band_count())
        .map(|band| reader.read_band(block, band).unwrap())
        .collect();
    for index in 0..CELLS_PER_BLOCK {
        assert_eq!(strata_of(&bands[0], index), beds[..2]);
        assert_eq!(strata_of(&bands[1], index), beds[2..3]);
        assert_eq!(strata_of(&bands[2], index), beds[3..]);
    }
    let down_to = |depth_m: f32| {
        reader
            .read_block(block, Depth::DownToM(depth_m))
            .unwrap()
            .columns
            .unwrap()
            .column(0)
            .strata()
            .collect::<Vec<_>>()
    };
    assert_eq!(down_to(MIDDLE_BAND_TOP_M), beds[..2]);
    assert_eq!(down_to(MIDDLE_BAND_TOP_M + 0.5), beds[..3]);
    assert_eq!(down_to(DEEP_BAND_TOP_M), beds[..3]);
    assert_eq!(down_to(DEEP_BAND_TOP_M + 0.5), beds);
}

#[test]
fn what_lies_under_a_stratum_of_unknown_thickness_is_in_the_deepest_band_and_is_still_found() {
    let layout = three_bands();
    let strata = rock_under_a_bed_of_unknown_thickness();
    let reader = GroundReader::open(write_ground(&layout, |_, _, _, _| {
        (
            0,
            ColumnState::default(),
            rock_under_a_bed_of_unknown_thickness(),
        )
    }))
    .unwrap();
    for block in layout.blocks.block_ids() {
        let bands: Vec<Band> = (0..layout.band_count())
            .map(|band| reader.read_band(block, band).unwrap())
            .collect();
        for index in 0..CELLS_PER_BLOCK {
            assert_eq!(strata_of(&bands[0], index), strata[..2]);
            assert_eq!(strata_of(&bands[1], index), []);
            assert_eq!(strata_of(&bands[2], index), strata[2..]);
            let has_deeper: Vec<bool> = bands
                .iter()
                .map(|band| band.has_deeper_strata[index])
                .collect();
            assert_eq!(
                has_deeper,
                [true, true, false],
                "a band with nothing in it over one with strata still says so"
            );
        }
        let whole = reader
            .read_block(block, Depth::Full)
            .unwrap()
            .columns
            .unwrap();
        assert!(
            whole
                .iter()
                .all(|column| column.strata().collect::<Vec<_>>() == strata)
        );
    }
}

#[test]
fn a_tile_down_to_a_depth_holds_the_strata_whose_tops_are_above_it() {
    let layout = layout();
    let reader = GroundReader::open(write_ground(&layout, cell)).unwrap();
    let face = Face::ALL[1];
    for (depth_m, tile) in [
        (
            0.01,
            Tile {
                face,
                level: 1,
                row: 3,
                column: 2,
            },
        ),
        (50.0, whole_face(face)),
        (
            5_000.0,
            Tile {
                face,
                level: 2,
                row: 1,
                column: 1,
            },
        ),
    ] {
        for read in read_tile(&reader, tile, Depth::DownToM(depth_m)) {
            let (_, _, whole) = cell(&layout, face, read.row, read.column);
            let ice = usize::from(whole[0] == ice_sheet());
            let mut top_depth_m = 0.0;
            let mut wanted = whole[..ice].to_vec();
            for stratum in &whole[ice..] {
                if top_depth_m < depth_m {
                    wanted.push(*stratum);
                }
                top_depth_m += stratum.thickness_m.unwrap_or(f32::INFINITY);
            }
            assert_eq!(
                read.strata,
                Some(wanted),
                "{depth_m} m at {} {}",
                read.row,
                read.column
            );
        }
    }
}

#[test]
fn down_to_no_depth_is_the_ice_alone_and_a_depth_that_is_no_number_is_refused() {
    let layout = layout();
    let reader = GroundReader::open(write_ground(&layout, cell)).unwrap();
    let face = Face::ALL[0];
    for depth_m in [0.0, -5.0] {
        for read in read_tile(&reader, whole_face(face), Depth::DownToM(depth_m)) {
            let (_, state, whole) = cell(&layout, face, read.row, read.column);
            let ice = usize::from(whole[0] == ice_sheet());
            assert_eq!(
                (read.strata, read.state),
                (Some(whole[..ice].to_vec()), state)
            );
        }
    }
    let refused = reader.read_tile(whole_face(face), Depth::DownToM(f32::NAN), |_| Ok(()));
    assert_eq!(
        refused.err().map(|error| error.kind()),
        Some(io::ErrorKind::InvalidInput)
    );
}

#[test]
fn a_tile_is_its_true_cells_whatever_its_level() {
    let layout = layout();
    let reader = GroundReader::open(write_ground(&layout, cell)).unwrap();
    let face = Face::ALL[4];
    let one = read_tile(
        &reader,
        Tile {
            face,
            level: 0,
            row: 5,
            column: 6,
        },
        Depth::Full,
    );
    assert_eq!(one.len(), 1);
    assert_eq!(
        (one[0].row, one[0].column, one[0].elevation_m),
        (5, 6, cell(&layout, face, 5, 6).0)
    );
    let four = read_tile(
        &reader,
        Tile {
            face,
            level: 1,
            row: 1,
            column: 3,
        },
        Depth::Surface,
    );
    assert_eq!(
        four.iter()
            .map(|cell| (cell.row, cell.column))
            .collect::<Vec<_>>(),
        [(2, 6), (2, 7), (3, 6), (3, 7)]
    );
    assert!(four.iter().all(|cell| cell.strata.is_none()));
    let mut patches = 0;
    reader
        .read_tile(whole_face(face), Depth::Surface, |_| Ok(patches += 1))
        .unwrap();
    assert_eq!(patches, 4, "a tile of four blocks comes a block at a time");
    assert!(
        reader
            .read_tile(
                Tile {
                    face,
                    level: 4,
                    row: 0,
                    column: 0
                },
                Depth::Surface,
                |_| Ok(())
            )
            .is_err()
    );
    assert!(
        reader
            .read_tile(
                Tile {
                    face,
                    level: 2,
                    row: 2,
                    column: 0
                },
                Depth::Surface,
                |_| Ok(())
            )
            .is_err()
    );
}

/// Bytes that say which of them were read.
struct Watched {
    bytes: Vec<u8>,
    read: Mutex<Vec<Range<u64>>>,
}

impl ReadAt for Watched {
    fn read_exact_at(&self, into: &mut [u8], offset: u64) -> io::Result<()> {
        self.read
            .lock()
            .unwrap()
            .push(offset..offset + into.len() as u64);
        self.bytes.read_exact_at(into, offset)
    }

    fn len(&self) -> io::Result<u64> {
        ReadAt::len(&self.bytes)
    }
}

#[test]
fn a_request_inflates_only_the_pieces_its_depth_reaches() {
    let layout = layout();
    let reader = GroundReader::open(Watched {
        bytes: write_ground(&layout, cell),
        read: Mutex::new(Vec::new()),
    })
    .unwrap();
    let block = BlockId {
        face: Face::ALL[3],
        row: 1,
        column: 1,
    };
    let first_piece = layout.blocks.block_index(block).unwrap() * layout.pieces_per_block();
    let bytes_of = |piece: usize| {
        let piece = reader.piece_locations[first_piece + piece];
        piece.offset..piece.offset + u64::from(piece.deflated_len)
    };
    let (surface, first_band, deep) = (bytes_of(SURFACE_PIECE), bytes_of(1), bytes_of(2));
    let tile = Tile {
        face: block.face,
        level: 0,
        row: 5,
        column: 6,
    };
    let wanted = [
        (Depth::Surface, vec![surface.clone()]),
        (
            Depth::DownToM(DEFAULT_FIRST_BAND_DEPTH_M),
            vec![surface.clone(), first_band.clone()],
        ),
        (
            Depth::DownToM(DEFAULT_FIRST_BAND_DEPTH_M + 0.5),
            vec![surface.clone(), first_band.clone(), deep.clone()],
        ),
        (Depth::Full, vec![surface, first_band, deep]),
    ];
    for (depth, wanted) in wanted {
        reader.from.read.lock().unwrap().clear();
        reader.read_tile(tile, depth, |_| Ok(())).unwrap();
        assert_eq!(*reader.from.read.lock().unwrap(), wanted, "{depth:?}");
    }
}

#[test]
fn a_band_with_nothing_in_it_or_under_it_takes_no_bytes_and_its_cells_say_nothing_lies_under() {
    let shallow = |layout: &GroundLayout, face: Face, row: u32, column: u32| {
        (
            cell(layout, face, row, column).0,
            ColumnState::default(),
            vec![soil(), basement()],
        )
    };
    let reader = GroundReader::open(write_ground(&layout(), shallow)).unwrap();
    for block in reader.layout().blocks.block_ids() {
        assert!(reader.is_empty_from_band(block, 1).unwrap());
        assert!(!reader.is_empty_from_band(block, 0).unwrap());
        assert!(
            reader
                .read_band(block, 0)
                .unwrap()
                .has_deeper_strata
                .iter()
                .all(|has_deeper| !has_deeper)
        );
        assert_eq!(reader.read_band(block, 1).unwrap().columns.strata_len(), 0);
    }
    let whole = read_tile(
        &reader,
        Tile {
            face: Face::ALL[0],
            level: 2,
            row: 1,
            column: 0,
        },
        Depth::Full,
    );
    assert!(
        whole
            .iter()
            .all(|cell| cell.strata == Some(vec![soil(), basement()]))
    );
}

#[test]
fn the_solid_ground_is_read_from_the_surface_to_the_metre() {
    let iced = |layout: &GroundLayout, face: Face, row: u32, column: u32| {
        let snow = Stratum {
            material: Some(Material::ICE),
            form: Some(Form::Snow),
            thickness_m: Some(30.3),
            ..Stratum::default()
        };
        let ice = Stratum {
            material: Some(Material::ICE),
            form: Some(Form::Ice),
            thickness_m: Some(1_200.4),
            ..Stratum::default()
        };
        (
            cell(layout, face, row, column).0,
            ColumnState::default(),
            vec![snow, ice, basement()],
        )
    };
    let reader = GroundReader::open(write_ground(&layout(), iced)).unwrap();
    let block = BlockId {
        face: Face::ALL[5],
        row: 0,
        column: 1,
    };
    let (surface, first_band) = (
        reader.read_surface(block).unwrap(),
        reader.read_band(block, 0).unwrap(),
    );
    for index in 0..CELLS_PER_BLOCK {
        assert_eq!(surface.ice_depth_m[index], 1_231);
        let true_solid_m =
            f32::from(surface.elevation_m[index]) - first_band.columns.column(index).ice_depth_m();
        assert!((surface.solid_elevation_m(index) as f32 - true_solid_m).abs() <= 0.5);
    }
}

#[test]
fn many_threads_read_different_blocks_through_one_reader_that_reads_in_order() {
    let layout = layout();
    let reader = GroundReader::open(LockedSeekReader::new(Cursor::new(write_ground(
        &layout, cell,
    ))))
    .unwrap();
    std::thread::scope(|scope| {
        for block in layout.blocks.block_ids() {
            let (reader, layout) = (&reader, &layout);
            scope.spawn(move || {
                let patch = reader.read_block(block, Depth::Full).unwrap();
                let columns = patch.columns.as_ref().unwrap();
                for (index, (row, column)) in layout.blocks.block_cells(block).enumerate() {
                    let (elevation_m, state, strata) = cell(layout, block.face, row, column);
                    assert_eq!(patch.surface.elevation_m[index], elevation_m);
                    assert_eq!(columns.column(index).state(), state);
                    assert_eq!(columns.column(index).strata().collect::<Vec<_>>(), strata);
                }
            });
        }
    });
}

#[test]
fn a_layout_whose_blocks_do_not_cut_its_grid_or_whose_bands_do_not_deepen_is_refused() {
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    for block_side in [3, 16] {
        assert_refused(
            writer
                .begin_ground(layout().with_block_side(block_side))
                .map(drop),
        );
    }
    let wider_than_any_block =
        GroundLayout::new(CubeGrid::new(4 * MAX_BLOCK_SIDE), recorded_traits())
            .with_block_side(2 * MAX_BLOCK_SIDE);
    assert_refused(writer.begin_ground(wider_than_any_block).map(drop));
    for band_tops_m in [
        vec![100.0, 50.0],
        vec![0.0],
        vec![f32::NAN],
        vec![50.0, 50.0],
    ] {
        assert_refused(
            writer
                .begin_ground(GroundLayout {
                    band_tops_m,
                    ..layout()
                })
                .map(drop),
        );
    }
    assert_eq!(
        GroundLayout::new(CubeGrid::new(128), recorded_traits())
            .blocks
            .block_side,
        DEFAULT_BLOCK_SIDE
    );
    assert_eq!(
        GroundLayout::new(CubeGrid::new(24), recorded_traits())
            .blocks
            .block_side,
        8
    );
    assert_eq!(
        GroundLayout::new(CubeGrid::new(2), recorded_traits())
            .blocks
            .block_side,
        2
    );
}

#[test]
fn a_ground_of_more_blocks_than_a_reader_will_list_is_refused_before_any_is_written() {
    // 1,366 is twice a prime, so its blocks are two cells a side and number 2.8 million.
    let many_blocks = GroundLayout::new(CubeGrid::new(1_366), recorded_traits());
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    assert_refused(writer.begin_ground(many_blocks).map(drop));
    writer.begin_ground(layout()).unwrap();
}

#[test]
fn a_ground_or_a_block_short_of_its_cells_or_given_too_many_is_refused() {
    let layout = layout();
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    assert_refused(writer.begin_ground(layout.clone()).unwrap().finish());
    assert_refused(Block::new(&layout).deflate());
    let first = layout.blocks.block_ids().next().unwrap();
    let mut block = build_block(&layout, first, cell);
    assert_refused(block.push(0, false, ColumnState::default(), &[basement()]));

    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    let mut ground = writer.begin_ground(layout.clone()).unwrap();
    let deflated = block.deflate().unwrap();
    for _ in 0..layout.blocks.block_count() {
        ground.write_block(&deflated).unwrap();
    }
    assert_refused(ground.write_block(&deflated));
    assert_refused(
        ground.write_block(&build_block(&three_bands(), first, cell).deflate().unwrap()),
    );
}

#[test]
fn a_block_gathered_for_another_layout_is_not_written() {
    let layout = layout();
    let first = layout.blocks.block_ids().next().unwrap();
    let deflate_for = |other: &GroundLayout| build_block(other, first, cell).deflate().unwrap();
    let smaller_blocks = layout.clone().with_block_side(BLOCK_SIDE / 2);
    let mut materials = layout.names.materials().to_vec();
    materials.swap(0, 1);
    let renumbered = GroundLayout {
        names: std::sync::Arc::new(
            NameTable::new(materials, layout.names.forms().to_vec()).unwrap(),
        ),
        ..layout.clone()
    };
    let same_names_apart = GroundLayout {
        names: std::sync::Arc::new(NameTable::known()),
        ..layout.clone()
    };

    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    let mut ground = writer.begin_ground(layout.clone()).unwrap();
    assert_refused(ground.write_block(&deflate_for(&smaller_blocks)));
    assert_refused(ground.write_block(&deflate_for(&renumbered)));
    ground.write_block(&deflate_for(&same_names_apart)).unwrap();
    assert_refused(ground.write_every_block(|id, block| {
        *block = build_block(&layout, id, cell);
        Ok(())
    }));
    // The refusal wrote nothing: the ground still takes exactly the blocks it was short of.
    let deflated = deflate_for(&layout);
    for _ in 1..layout.blocks.block_count() {
        ground.write_block(&deflated).unwrap();
    }
    ground.finish().unwrap();
}

#[test]
fn the_sizes_of_the_pieces_are_those_the_file_holds() {
    let layout = layout();
    let file = write_ground(&layout, cell);
    let reader = GroundReader::open(file.clone()).unwrap();
    let sizes = reader.piece_sizes();
    assert_eq!(sizes.len(), 1 + layout.band_count());
    let cells_per_block = layout.blocks.cells_per_block();
    let surface_bytes_per_block =
        cells_per_block * 2 * size_of::<u16>() + cells_per_block.div_ceil(u8::BITS as usize);
    let surface_bytes = (layout.blocks.block_count() * surface_bytes_per_block) as u64;
    assert_eq!(sizes[SURFACE_PIECE].inflated_bytes, surface_bytes);
    let (_, section) = ground_section(&file);
    let deflated: u64 = sizes.iter().map(|sizes| sizes.deflated_bytes).sum();
    assert_eq!(deflated, section.len() as u64);
    assert!(
        sizes
            .iter()
            .all(|sizes| sizes.deflated_bytes > 0 && sizes.inflated_bytes > 0)
    );
}

#[test]
fn ice_deeper_than_the_surface_can_say_is_stored_as_the_most_it_can() {
    let ice_world = |_: &GroundLayout, _: Face, _: u32, _: u32| {
        let ice = Stratum {
            thickness_m: Some(40_000.0),
            ..ice_sheet()
        };
        (0, ColumnState::default(), vec![ice, ice, basement()])
    };
    let layout = layout();
    let reader = GroundReader::open(write_ground(&layout, ice_world)).unwrap();
    let block = layout.blocks.block_ids().next().unwrap();
    let surface = reader.read_surface(block).unwrap();
    assert!(
        surface
            .ice_depth_m
            .iter()
            .all(|&depth_m| depth_m == u16::MAX)
    );
    let first_band = reader.read_band(block, 0).unwrap();
    assert_eq!(first_band.columns.column(0).ice_depth_m(), 80_000.0);
}

#[test]
fn a_block_refuses_a_column_numbered_by_other_names_or_recording_other_traits() {
    let layout = layout();
    let granite = Stratum {
        material: Some(Material::GRANITE),
        form: Some(Form::Solid),
        ..Stratum::default()
    };
    let few_names = std::sync::Arc::new(
        NameTable::new(vec!["granite".to_owned()], vec!["solid".to_owned()]).unwrap(),
    );
    let mut other_names = crate::columns::Columns::new(few_names, layout.recorded_traits);
    other_names
        .push(ColumnState::default(), &[granite])
        .unwrap();
    let mut other_traits = crate::columns::Columns::new(
        std::sync::Arc::clone(&layout.names),
        RecordedTraits {
            rust: true,
            ..layout.recorded_traits
        },
    );
    other_traits
        .push(ColumnState::default(), &[granite])
        .unwrap();
    let mut same = crate::columns::Columns::new(
        std::sync::Arc::new(NameTable::known()),
        layout.recorded_traits,
    );
    same.push(ColumnState::default(), &[granite]).unwrap();

    let mut block = Block::new(&layout);
    assert_refused(block.push_column(0, false, other_names.column(0)));
    assert_refused(block.push_column(0, false, other_traits.column(0)));
    block.push_column(0, false, same.column(0)).unwrap();
}

#[test]
fn a_cleared_block_gathers_another_block_the_same_as_a_new_one() {
    let layout = layout();
    let mut blocks = layout.blocks.block_ids();
    let (first, second) = (blocks.next().unwrap(), blocks.next().unwrap());
    let mut reused = build_block(&layout, first, cell);
    reused.clear();
    for (row, column) in layout.blocks.block_cells(second) {
        let (elevation_m, state, strata) = cell(&layout, second.face, row, column);
        let is_sea = is_sea_cell(&layout, second.face, row, column);
        reused.push(elevation_m, is_sea, state, &strata).unwrap();
    }
    assert!(reused.deflate().unwrap() == build_block(&layout, second, cell).deflate().unwrap());
    assert!(reused.deflate().unwrap() != build_block(&layout, first, cell).deflate().unwrap());
}

#[test]
fn a_planet_without_ground_and_a_file_cut_short_are_refused() {
    let writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    assert_refused(GroundReader::open(writer.finish().unwrap()).map(drop));
    let whole = write_ground(&layout(), cell);
    assert!(GroundReader::open(whole[..whole.len() - 1].to_vec()).is_err());
}

/// What the directory says of a written planet's ground, and the section's bytes.
fn ground_section(file: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let planet = PlanetReader::open(Cursor::new(file)).unwrap();
    let entry = planet.entry(SECTION_NAME).unwrap();
    let bytes = entry.offset() as usize..(entry.offset() + entry.deflated_len) as usize;
    (entry.description().to_vec(), file[bytes].to_vec())
}

/// A planet whose ground is these bytes, described so.
fn file_of_ground(description: Vec<u8>, section: &[u8]) -> Vec<u8> {
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    writer
        .begin_section(SECTION_NAME, SectionKind::Ground, description.len())
        .unwrap();
    writer.write_piece(section, 0).unwrap();
    writer.end_section(description).unwrap();
    writer.finish().unwrap()
}

fn encoded(layout: &GroundLayout) -> Vec<u8> {
    let mut description = Vec::new();
    layout.encode(&mut description).unwrap();
    description
}

#[test]
fn a_ground_whose_pieces_are_not_those_its_layout_has_is_refused() {
    let layout = layout();
    let (description, section) = ground_section(&write_ground(&layout, cell));
    let lengths_start = description.len() - layout.piece_count() * PIECE_LENGTHS_BYTES;
    let open = |description: Vec<u8>| GroundReader::open(file_of_ground(description, &section));
    let with_length = |offset: usize, change: fn(u32) -> u32| {
        let mut changed = description.clone();
        let at = lengths_start + offset;
        let length = u32::from_le_bytes(changed[at..at + size_of::<u32>()].try_into().unwrap());
        changed[at..at + size_of::<u32>()].copy_from_slice(&change(length).to_le_bytes());
        changed
    };
    let (deflated, inflated) = (0, size_of::<u32>());
    let first_band = PIECE_LENGTHS_BYTES;

    let reader = open(description.clone()).unwrap();
    let first = layout.blocks.block_ids().next().unwrap();
    assert_eq!(
        reader
            .read_block(first, Depth::Full)
            .unwrap()
            .columns
            .unwrap()
            .column(0)
            .strata()
            .collect::<Vec<_>>(),
        cell(&layout, first.face, 0, 0).2
    );

    assert_refused(open(with_length(deflated, |length| length + 1)));
    assert_refused(open(with_length(inflated, |length| length + 1)));
    assert_refused(open(with_length(first_band + inflated, |_| u32::MAX)));
    assert_refused(open(
        description[..description.len() - PIECE_LENGTHS_BYTES].to_vec(),
    ));
    assert_refused(open(
        [description.clone(), vec![0; PIECE_LENGTHS_BYTES]].concat(),
    ));
    assert_refused(open(description[..lengths_start].to_vec()));

    let shorter_band = open(with_length(first_band + inflated, |length| length - 1)).unwrap();
    assert_refused(shorter_band.read_band(first, 0));
    shorter_band.read_surface(first).unwrap();
}

#[test]
fn a_layout_of_more_blocks_than_its_description_lists_is_refused_before_room_is_made_for_them() {
    let open = |layout: GroundLayout| GroundReader::open(file_of_ground(encoded(&layout), &[]));
    let blocks_of_one_cell = |cells_per_side: u32| {
        GroundLayout::new(CubeGrid::new(cells_per_side), recorded_traits()).with_block_side(1)
    };
    assert_refused(open(blocks_of_one_cell(1 << 20)));
    assert_refused(open(blocks_of_one_cell(1 << 31)));
    assert_refused(open(
        blocks_of_one_cell(4 * MAX_BLOCK_SIDE).with_block_side(2 * MAX_BLOCK_SIDE),
    ));
    let mut no_cells = encoded(&layout());
    no_cells[..size_of::<u32>()].fill(0);
    assert_refused(GroundReader::open(file_of_ground(no_cells, &[])));
}

#[test]
fn pieces_that_do_not_fill_their_blocks_cells_are_refused() {
    let layout = layout();
    assert_refused(Surface::decode(CELLS_PER_BLOCK, &[0; 63]));
    let reader = GroundReader::open(write_ground(&layout, cell)).unwrap();
    let band = reader
        .read_band(layout.blocks.block_ids().next().unwrap(), 0)
        .unwrap();
    let mut bytes = Vec::new();
    band.encode(&mut bytes, true);
    assert_eq!(Band::decode(&layout, true, &bytes).unwrap(), band);
    assert_refused(Band::decode(&layout, true, &bytes[..bytes.len() - 1]));
    assert_refused(Band::decode(
        &layout,
        true,
        &[bytes.clone(), vec![0]].concat(),
    ));
    assert_refused(Band::decode(&layout, true, &bytes[..5]));
    assert_refused(Band::decode(&layout, false, &bytes));
}
