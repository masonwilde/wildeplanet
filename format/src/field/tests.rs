use std::io::{self, Cursor};

use super::*;
use crate::blocks::{MAX_BLOCK_SIDE, Tile};
use crate::columns::RecordedTraits;
use crate::ground::GroundLayout;
use crate::pieces::DeflatedPiece;
use crate::planet::tests::{assert_refused, header};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};

const MONTHS: u32 = 12;

/// A description on a grid cut into blocks of this side.
fn in_blocks_of(block_side: u32, description: FieldDescription) -> FieldDescription {
    FieldDescription {
        blocks: BlockLayout {
            block_side,
            ..description.blocks
        },
        ..description
    }
}

/// One layer on a grid of eight a side in blocks of four, every value its own.
fn elevation() -> Field {
    let grid = CubeGrid::new(8);
    let description = FieldDescription {
        unit: "m".to_owned(),
        ..in_blocks_of(
            4,
            FieldDescription::plain("elevation", grid, StoredType::I16),
        )
    };
    Field::new(
        description,
        Values::I16(
            (0..grid.sample_count())
                .map(|sample| sample as i16 * 37 - 3000)
                .collect(),
        ),
    )
    .unwrap()
}

/// Twelve layers on a grid of four a side in blocks of two, every value its own.
fn temperature() -> Field {
    let grid = CubeGrid::new(4);
    let description = FieldDescription {
        layer_count: MONTHS,
        scale: 0.1,
        no_data: Some(f64::from(i16::MIN)),
        unit: "°C".to_owned(),
        layer_names: LayerNames::Year {
            first_start_year_fraction: 0.0277,
        },
        ..in_blocks_of(
            2,
            FieldDescription::plain("temperature", grid, StoredType::I16),
        )
    };
    let values = (0..description.value_count())
        .map(|index| index as i16 - 400)
        .collect();
    Field::new(description, Values::I16(values)).unwrap()
}

fn biome() -> Field {
    let grid = CubeGrid::new(2);
    let description = FieldDescription {
        category_names: vec!["forest".to_owned(), "tundra".to_owned()],
        ..FieldDescription::plain("biome", grid, StoredType::U8)
    };
    Field::new(
        description,
        Values::U8(
            (0..grid.sample_count())
                .map(|index| (index % 3) as u8)
                .collect(),
        ),
    )
    .unwrap()
}

fn written(fields: &[Field]) -> Vec<u8> {
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    for field in fields {
        writer.write_field(field).unwrap();
    }
    writer.finish().unwrap()
}

/// A file of one field whose entry holds this description and whose pieces are these, each
/// listed with the lengths given for it.
fn file_of_field(name: &str, mut description: Vec<u8>, pieces: &[(DeflatedPiece, u32)]) -> Vec<u8> {
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    writer.begin_section(name, SectionKind::Field).unwrap();
    for (piece, listed_inflated_len) in pieces {
        writer.write_piece(&piece.deflated, 0).unwrap();
        description.extend_from_slice(&(piece.deflated.len() as u32).to_le_bytes());
        description.extend_from_slice(&listed_inflated_len.to_le_bytes());
    }
    writer.end_section(description).unwrap();
    writer.finish().unwrap()
}

/// The pieces of a field as its writer deflates them, each with its true inflated length.
fn pieces_of(field: &Field) -> Vec<(DeflatedPiece, u32)> {
    field
        .description()
        .blocks
        .block_ids()
        .map(|block| {
            let piece = DeflatedPiece::new(&field.block_values(block).encode()).unwrap();
            let inflated_len = piece.inflated_len;
            (piece, inflated_len)
        })
        .collect()
}

fn open(file: Vec<u8>, name: &str) -> io::Result<Option<FieldReader<Vec<u8>>>> {
    FieldReader::open(file, name)
}

#[test]
fn a_planet_of_several_fields_reads_back_the_same_whole_through_either_reader() {
    let fields = [elevation(), temperature(), biome()];
    let file = written(&fields);
    let mut planet = PlanetReader::open(Cursor::new(&file)).unwrap();
    for field in &fields {
        let name = &field.description().name;
        assert_eq!(planet.read_field(name).unwrap().as_ref(), Some(field));
        let reader = open(file.clone(), name).unwrap().unwrap();
        assert_eq!(&reader.read_field().unwrap(), field);
    }
    assert_eq!(planet.read_field("rain").unwrap(), None);
    assert!(open(file, "rain").unwrap().is_none());
}

#[test]
fn a_field_is_read_with_the_bytes_of_every_other_section_spoiled() {
    let fields = [elevation(), temperature(), biome()];
    let mut bytes = written(&fields);
    let planet = PlanetReader::open(Cursor::new(bytes.clone())).unwrap();
    for other in ["elevation", "biome"] {
        let entry = planet.entry(other).unwrap();
        let section = entry.offset() as usize..(entry.offset() + entry.deflated_len) as usize;
        bytes[section].fill(0xff);
    }
    let mut spoiled = PlanetReader::open(Cursor::new(bytes)).unwrap();
    assert_eq!(
        spoiled.read_field("temperature").unwrap(),
        Some(temperature())
    );
    assert!(spoiled.read_field("elevation").is_err());
}

#[test]
fn a_block_is_read_with_the_bytes_of_every_other_block_spoiled() {
    let field = elevation();
    let blocks = field.description().blocks;
    let wanted = blocks.block_ids().nth(7).unwrap();
    let mut bytes = written(std::slice::from_ref(&field));
    let entry = PlanetReader::open(Cursor::new(bytes.clone()))
        .unwrap()
        .entry("elevation")
        .unwrap()
        .clone();
    let piece_lens: Vec<usize> = pieces_of(&field)
        .iter()
        .map(|(piece, _)| piece.deflated.len())
        .collect();
    let mut offset = entry.offset() as usize;
    for (index, len) in piece_lens.into_iter().enumerate() {
        if index != blocks.block_index(wanted).unwrap() {
            bytes[offset..offset + len].fill(0xff);
        }
        offset += len;
    }
    let reader = open(bytes, "elevation").unwrap().unwrap();
    assert_eq!(
        reader.read_block(wanted).unwrap(),
        field.block_values(wanted)
    );
    let other = blocks.block_ids().next().unwrap();
    assert!(reader.read_block(other).is_err());
}

#[test]
fn a_block_holds_each_layer_after_the_last_in_the_blocks_own_order() {
    let field = temperature();
    let description = field.description();
    let block = description.blocks.block_ids().nth(5).unwrap();
    let values = field.block_values(block);
    assert_eq!(values.len(), description.block_value_count());
    let cells: Vec<(u32, u32)> = description.blocks.block_cells(block).collect();
    for layer in 0..MONTHS as usize {
        for (cell, &(row, column)) in cells.iter().enumerate() {
            let sample = description
                .blocks
                .grid
                .sample_index(block.face, row, column);
            assert_eq!(
                description.value_of(values.raw_value(layer * cells.len() + cell)),
                field.value(layer, sample)
            );
        }
    }
}

#[test]
fn a_tile_holds_the_fields_values_at_its_cells_whether_within_a_block_or_across_several() {
    let field = temperature();
    let description = field.description();
    let grid = description.blocks.grid;
    let reader = open(written(std::slice::from_ref(&field)), "temperature")
        .unwrap()
        .unwrap();
    for (level, row, column) in [(0, 3, 1), (1, 1, 0), (2, 0, 0)] {
        let tile = Tile {
            face: Face::MinusY,
            level,
            row,
            column,
        };
        let mut cells_seen = 0;
        reader
            .read_tile(tile, |patch| {
                let cells = (patch.row_count * patch.column_count) as usize;
                assert_eq!(patch.values.len(), cells * MONTHS as usize);
                for layer in 0..MONTHS as usize {
                    for cell in 0..cells {
                        let (row, column) = (
                            patch.first_row + cell as u32 / patch.column_count,
                            patch.first_column + cell as u32 % patch.column_count,
                        );
                        assert_eq!(
                            description.value_of(patch.values.raw_value(layer * cells + cell)),
                            field.value(layer, grid.sample_index(patch.face, row, column)),
                            "level {level} layer {layer} row {row} column {column}"
                        );
                    }
                }
                cells_seen += cells;
                Ok(())
            })
            .unwrap();
        assert_eq!(cells_seen, 1 << (2 * level));
    }
    let off_face = Tile {
        face: Face::MinusY,
        level: 3,
        row: 0,
        column: 0,
    };
    assert_eq!(
        reader.read_tile(off_face, |_| Ok(())).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}

#[test]
fn a_field_on_the_grounds_grid_is_cut_into_the_grounds_blocks() {
    for cells_per_side in [2, 24, 128, 1024] {
        let grid = CubeGrid::new(cells_per_side);
        assert_eq!(
            FieldDescription::plain("biome", grid, StoredType::U8).blocks,
            GroundLayout::new(grid, RecordedTraits::default()).blocks
        );
    }
}

#[test]
fn a_field_is_described_without_being_inflated() {
    let planet = PlanetReader::open(Cursor::new(written(&[temperature()]))).unwrap();
    assert_eq!(
        planet.field_description("temperature").unwrap(),
        Some(temperature().description().clone())
    );
    assert_eq!(planet.field_description("rain").unwrap(), None);
}

#[test]
fn a_value_is_its_stored_number_scaled_and_no_data_is_none() {
    let description = temperature().description().clone();
    let samples_per_layer = description.blocks.grid.sample_count();
    let last_layer = MONTHS as usize - 1;
    let mut values = vec![0i16; description.value_count()];
    values[5] = -123;
    values[6] = i16::MIN;
    values[last_layer * samples_per_layer + 5] = 77;
    let field = Field::new(description, Values::I16(values)).unwrap();
    assert_eq!(field.value(0, 5), Some(-12.3));
    assert_eq!(field.value(0, 6), None);
    assert_eq!(field.value(last_layer, 5), Some(7.7));
    assert_eq!(field.value(last_layer, 6), Some(0.0));
}

#[test]
fn a_value_is_asked_only_of_a_sample_and_a_layer_the_field_has() {
    let field = temperature();
    let samples_per_layer = field.description().blocks.grid.sample_count();
    let past_the_layer = std::panic::catch_unwind(|| field.value(0, samples_per_layer));
    assert!(
        past_the_layer.is_err(),
        "the next layer's value was handed back"
    );
    assert!(std::panic::catch_unwind(|| field.value(MONTHS as usize, 0)).is_err());
}

#[test]
fn a_field_whose_values_do_not_fit_its_description_is_refused() {
    let description = elevation().description().clone();
    assert_refused(Field::new(description.clone(), Values::I16(vec![0; 10])));
    assert_refused(Field::new(
        description.clone(),
        Values::U8(vec![0; description.value_count()]),
    ));
    let named = FieldDescription {
        layer_count: 2,
        layer_names: LayerNames::Named(vec!["gold".to_owned()]),
        ..description
    };
    assert_refused(Field::new(
        named.clone(),
        Values::I16(vec![0; named.value_count()]),
    ));
}

#[test]
fn a_field_written_block_by_block_on_one_thread_is_the_file_written_across_many() {
    let field = temperature();
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    let mut blocks = writer.begin_field(field.description().clone()).unwrap();
    for block in field.description().blocks.block_ids() {
        blocks.write_block(&field.block_values(block)).unwrap();
    }
    blocks.finish().unwrap();
    assert_eq!(writer.finish().unwrap(), written(&[field]));
}

#[test]
fn a_writer_refuses_a_block_of_other_values_too_many_blocks_and_a_field_short_of_them() {
    let field = elevation();
    let description = field.description().clone();
    let first = description.blocks.block_ids().next().unwrap();
    let block = field.block_values(first);
    let begin = || PlanetWriter::begin(Vec::new(), &header()).unwrap();

    let mut writer = begin();
    let mut blocks = writer.begin_field(description.clone()).unwrap();
    assert_refused(blocks.write_block(&Values::I16(vec![0; block.len() - 1])));
    assert_refused(blocks.write_block(&Values::U16(vec![0; block.len()])));
    blocks.write_block(&block).unwrap();
    assert_refused(blocks.write_every_block(|_| Ok(block.clone())));
    for _ in 1..description.blocks.block_count() {
        blocks.write_block(&block).unwrap();
    }
    assert_refused(blocks.write_block(&block));
    blocks.finish().unwrap();

    let mut writer = begin();
    let mut short = writer.begin_field(description.clone()).unwrap();
    short.write_block(&block).unwrap();
    assert_refused(short.finish());
}

#[test]
fn a_field_of_more_layers_than_a_blocks_piece_holds_is_refused_before_it_is_opened() {
    let grid = CubeGrid::new(MAX_BLOCK_SIDE);
    let layers_past_a_piece = (u32::MAX / (MAX_BLOCK_SIDE * MAX_BLOCK_SIDE)) + 1;
    let too_many_layers = FieldDescription {
        layer_count: layers_past_a_piece,
        ..in_blocks_of(
            MAX_BLOCK_SIDE,
            FieldDescription::plain("huge", grid, StoredType::U8),
        )
    };
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    assert_refused(writer.begin_field(too_many_layers.clone()).map(drop));
    let fits = FieldDescription {
        layer_count: layers_past_a_piece - 1,
        ..too_many_layers
    };
    writer.begin_field(fits).unwrap();
}

#[test]
fn pieces_that_are_not_one_a_block_each_of_a_blocks_length_are_refused_at_open() {
    let field = elevation();
    let description = field.description().encode().unwrap();
    let pieces = pieces_of(&field);
    let open_with = |pieces: &[(DeflatedPiece, u32)]| {
        open(
            file_of_field("elevation", description.clone(), pieces),
            "elevation",
        )
    };
    open_with(&pieces).unwrap().unwrap();

    assert_refused(open_with(&pieces[1..]));
    assert_refused(open_with(&[pieces.clone(), pieces[..1].to_vec()].concat()));

    let mut shorter_block = pieces.clone();
    shorter_block[2].1 -= 1;
    assert_refused(open_with(&shorter_block));
}

#[test]
fn pieces_longer_in_the_file_than_their_lengths_say_are_refused_at_open() {
    let field = elevation();
    let mut description = field.description().encode().unwrap();
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    writer
        .begin_section("elevation", SectionKind::Field)
        .unwrap();
    for (piece, _) in pieces_of(&field) {
        writer.write_piece(&piece.deflated, 0).unwrap();
        piece.encode_lengths(&mut description);
    }
    writer.write_piece(&[0; 3], 0).unwrap();
    writer.end_section(description).unwrap();
    assert_refused(open(writer.finish().unwrap(), "elevation"));
}

#[test]
fn a_field_that_says_it_holds_more_than_its_bytes_could_inflate_to_is_not_made_room_for() {
    let grid = CubeGrid::new(MAX_BLOCK_SIDE);
    let description = in_blocks_of(
        MAX_BLOCK_SIDE,
        FieldDescription::plain("huge", grid, StoredType::U8),
    );
    let block_len = description.block_len_bytes().unwrap();
    let one_byte = DeflatedPiece {
        deflated: vec![0],
        inflated_len: block_len,
    };
    let pieces = vec![(one_byte, block_len); description.blocks.block_count()];
    let file = file_of_field("huge", description.encode().unwrap(), &pieces);
    let reader = open(file.clone(), "huge").unwrap().unwrap();
    let refusal = |result: io::Result<Field>| result.unwrap_err().to_string();
    assert_eq!(
        refusal(reader.read_field()),
        read::CANNOT_INFLATE_TO_ITS_LENGTH
    );
    let mut planet = PlanetReader::open(Cursor::new(file)).unwrap();
    assert_eq!(
        refusal(planet.read_field("huge").map(Option::unwrap)),
        read::CANNOT_INFLATE_TO_ITS_LENGTH
    );
}

#[test]
fn a_description_cut_short_or_of_a_type_or_layers_no_reader_knows_is_refused() {
    let decode = |bytes: &[u8]| FieldDescription::decode("field", &mut ByteReader(bytes));
    let description = FieldDescription {
        layer_count: 2,
        layer_names: LayerNames::Named(vec!["gold".to_owned(), "tin".to_owned()]),
        ..FieldDescription::plain("field", CubeGrid::new(4), StoredType::U16)
    };
    let bytes = description.encode().unwrap();
    assert_eq!(decode(&bytes).unwrap(), description);
    for len in 0..bytes.len() {
        assert_refused(decode(&bytes[..len]));
    }

    let mut no_cells = bytes.clone();
    no_cells[..size_of::<u32>()].fill(0);
    assert_refused(decode(&no_cells));

    let mut blocks_of_three = bytes.clone();
    blocks_of_three[size_of::<u32>()] = 3;
    assert_refused(decode(&blocks_of_three));

    let type_code_offset = 3 * size_of::<u32>();
    let mut unknown_type = bytes.clone();
    unknown_type[type_code_offset] = StoredType::ALL.len() as u8 + 1;
    assert_refused(decode(&unknown_type));

    let plain = FieldDescription::plain("field", CubeGrid::new(4), StoredType::U16)
        .encode()
        .unwrap();
    let layer_names_code_offset = plain.len() - 1 - size_of::<u16>();
    let mut unknown_layers = plain;
    unknown_layers[layer_names_code_offset] = u8::MAX;
    assert_refused(decode(&unknown_layers));
}
