use std::io::{self, Cursor};

use super::*;
use crate::blocks::{MAX_BLOCK_SIDE, Tile};
use crate::climate::{JANUARY_START_YEAR_FRACTION, YEAR_PART_COUNT, temperature};
use crate::columns::RecordedTraits;
use crate::ground::GroundLayout;
use crate::pieces::{DeflatedPiece, description_len_with_pieces};
use crate::planet::tests::{assert_refused, header};
use crate::planet::{PlanetReader, PlanetWriter, SectionKind};

/// How far a value read back may lie past half its field's scale from the value written, for
/// the rounding of the arithmetic itself.
const ROUNDING_TOLERANCE: f64 = 1e-9;

/// Panics unless a value read back is the value written to within half its field's scale.
pub(crate) fn assert_within_half_scale(read: f64, written: f64, scale: f64) {
    assert!(
        (read - written).abs() <= scale / 2.0 + ROUNDING_TOLERANCE,
        "{read} read back for {written}"
    );
}

/// One layer on a grid of eight a side in blocks of four, every value its own.
fn elevation() -> Field {
    let grid = CubeGrid::new(8);
    let description = FieldDescription {
        unit: "m".to_owned(),
        ..FieldDescription::plain("elevation", grid, StoredType::I16).with_block_side(4)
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
    let description =
        temperature::description(CubeGrid::new(4), JANUARY_START_YEAR_FRACTION).with_block_side(2);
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

/// A field of numbers too great for any type but the widest whole one.
fn drains_to() -> Field {
    let grid = CubeGrid::new(2);
    let description = FieldDescription::plain("drains_to", grid, StoredType::U32);
    let numbers = (0..grid.sample_count()).map(|index| u32::MAX - index as u32);
    Field::new(description, Values::U32(numbers.collect())).unwrap()
}

fn file_of_fields(fields: &[Field]) -> Vec<u8> {
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    for field in fields {
        writer.write_field(field).unwrap();
    }
    writer.finish().unwrap()
}

/// A file of one field whose entry holds this description and whose pieces are these, each
/// listed with the lengths it says, then these bytes more that no piece lists.
fn file_of_pieces(
    name: &str,
    mut description: Vec<u8>,
    pieces: &[DeflatedPiece],
    unlisted: &[u8],
) -> Vec<u8> {
    let description_len = description_len_with_pieces(pieces.len(), description.len()).unwrap();
    let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
    writer
        .begin_section(name, SectionKind::Field, description_len)
        .unwrap();
    for piece in pieces {
        writer.write_piece(&piece.deflated, 0).unwrap();
        piece.encode_lengths(&mut description);
    }
    writer.write_piece(unlisted, 0).unwrap();
    writer.end_section(description).unwrap();
    writer.finish().unwrap()
}

/// The pieces of a field as its writer deflates them.
fn pieces_of(field: &Field) -> Vec<DeflatedPiece> {
    field
        .description()
        .blocks
        .block_ids()
        .map(|block| DeflatedPiece::new(&field.block_values(block).encode()).unwrap())
        .collect()
}

#[test]
fn a_planet_of_several_fields_reads_back_the_same_whole_through_either_reader() {
    let fields = [elevation(), temperature(), biome(), drains_to()];
    let file = file_of_fields(&fields);
    let mut planet = PlanetReader::open(Cursor::new(&file)).unwrap();
    for field in &fields {
        let name = &field.description().name;
        assert_eq!(planet.read_field(name).unwrap().as_ref(), Some(field));
        let reader = FieldReader::open(file.clone(), name).unwrap().unwrap();
        assert_eq!(&reader.read_field().unwrap(), field);
    }
    assert_eq!(planet.read_field("rain").unwrap(), None);
    assert!(FieldReader::open(file, "rain").unwrap().is_none());
}

#[test]
fn a_sampled_field_holds_the_fields_own_numbers_at_each_samples_middle_in_every_layer() {
    for field in [elevation(), temperature()] {
        let name = &field.description().name;
        let file = file_of_fields(std::slice::from_ref(&field));
        let reader = FieldReader::open(file, name).unwrap().unwrap();
        let own_side = field.description().grid().cells_per_side();
        for cells_per_side in [1, 2, own_side, 2 * own_side] {
            let sampled = reader.read_sampled(cells_per_side).unwrap();
            let grid = sampled.description().grid();
            assert_eq!(grid, CubeGrid::new(cells_per_side.min(own_side)));
            assert_eq!(sampled.description().unit, field.description().unit);
            for layer in 0..field.description().layer_count as usize {
                for sample in 0..grid.sample_count() {
                    let (face, row, column) = grid.sample_at(sample);
                    let middle = grid.sample_direction(face, row, column);
                    let source = field.description().grid();
                    let (face, row, column) = source.sample_containing(middle);
                    let source = source.sample_index(face, row, column);
                    assert_eq!(sampled.value(layer, sample), field.value(layer, source));
                }
            }
        }
    }
}

#[test]
fn a_field_is_read_with_the_bytes_of_every_other_section_spoiled() {
    let fields = [elevation(), temperature(), biome()];
    let mut bytes = file_of_fields(&fields);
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
    let block_layout = field.description().blocks;
    let wanted = block_layout.block_ids().nth(7).unwrap();
    let mut bytes = file_of_fields(std::slice::from_ref(&field));
    let entry = PlanetReader::open(Cursor::new(bytes.clone()))
        .unwrap()
        .entry("elevation")
        .unwrap()
        .clone();
    let piece_lens: Vec<usize> = pieces_of(&field)
        .iter()
        .map(|piece| piece.deflated.len())
        .collect();
    let mut offset = entry.offset() as usize;
    for (index, len) in piece_lens.into_iter().enumerate() {
        if index != block_layout.block_index(wanted).unwrap() {
            bytes[offset..offset + len].fill(0xff);
        }
        offset += len;
    }
    let reader = FieldReader::open(bytes, "elevation").unwrap().unwrap();
    assert_eq!(
        reader.read_block(wanted).unwrap(),
        field.block_values(wanted)
    );
    let other = block_layout.block_ids().next().unwrap();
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
    for layer in 0..YEAR_PART_COUNT {
        for (cell, &(row, column)) in cells.iter().enumerate() {
            let sample = description.grid().sample_index(block.face, row, column);
            assert_eq!(
                description.value_of(values.stored_number(layer * cells.len() + cell)),
                field.value(layer, sample)
            );
        }
    }
}

#[test]
fn a_tile_holds_the_fields_values_at_its_cells_whether_within_a_block_or_across_several() {
    let field = temperature();
    let description = field.description();
    let grid = description.grid();
    let reader = FieldReader::open(file_of_fields(std::slice::from_ref(&field)), "temperature")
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
                assert_eq!(patch.values.len(), cells * YEAR_PART_COUNT);
                for layer in 0..YEAR_PART_COUNT {
                    for cell in 0..cells {
                        let (row, column) = (
                            patch.first_row + cell as u32 / patch.column_count,
                            patch.first_column + cell as u32 % patch.column_count,
                        );
                        assert_eq!(
                            description.value_of(patch.values.stored_number(layer * cells + cell)),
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
    let planet = PlanetReader::open(Cursor::new(file_of_fields(&[temperature()]))).unwrap();
    assert_eq!(
        planet.field_description("temperature").unwrap(),
        Some(temperature().description().clone())
    );
    assert_eq!(planet.field_description("rain").unwrap(), None);
}

#[test]
fn a_value_is_its_stored_number_scaled_and_no_data_is_none() {
    let description = temperature().description().clone();
    let samples_per_layer = description.grid().sample_count();
    let last_layer = YEAR_PART_COUNT - 1;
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
    let samples_per_layer = field.description().grid().sample_count();
    let past_the_layer = std::panic::catch_unwind(|| field.value(0, samples_per_layer));
    assert!(
        past_the_layer.is_err(),
        "the next layer's value was handed back"
    );
    assert!(std::panic::catch_unwind(|| field.value(YEAR_PART_COUNT, 0)).is_err());
}

#[test]
fn a_year_that_begins_at_no_number_is_refused_written_or_read() {
    let description = temperature().description().clone();
    let decode = |description: &FieldDescription| {
        let bytes = description.encode().unwrap();
        FieldDescription::decode("temperature", &mut ByteReader(&bytes))
    };
    decode(&description).unwrap();
    for first_start_year_fraction in [f64::NAN, f64::INFINITY] {
        let begun_nowhere = FieldDescription {
            layer_names: LayerNames::Year {
                first_start_year_fraction,
            },
            ..description.clone()
        };
        assert_refused(decode(&begun_nowhere));
        let mut writer = PlanetWriter::begin(Vec::new(), &header()).unwrap();
        assert_refused(writer.begin_field(begun_nowhere).map(drop));
    }
}

#[test]
fn a_stored_number_is_the_nearest_its_type_holds_that_is_not_no_data() {
    let description = temperature().description().clone();
    let no_data = description.no_data.unwrap();
    assert_eq!(description.stored_number_of(Some(-12.34)), -123.0);
    assert_eq!(description.stored_number_of(None), no_data);
    assert_eq!(description.stored_number_of(Some(f64::NAN)), no_data);
    assert_eq!(description.stored_number_of(Some(-1e9)), no_data + 1.0);
    assert_eq!(description.stored_number_of(Some(1e9)), f64::from(i16::MAX));
    let unscaled = FieldDescription::plain("height", CubeGrid::new(1), StoredType::F32);
    assert_eq!(unscaled.stored_number_of(Some(0.25)), 0.25);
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
    let mut field_writer = writer.begin_field(field.description().clone()).unwrap();
    for block in field.description().blocks.block_ids() {
        field_writer
            .write_block(&field.block_values(block))
            .unwrap();
    }
    field_writer.finish().unwrap();
    assert_eq!(writer.finish().unwrap(), file_of_fields(&[field]));
}

#[test]
fn a_writer_refuses_a_block_of_other_values_too_many_blocks_and_a_field_short_of_them() {
    let field = elevation();
    let description = field.description().clone();
    let first = description.blocks.block_ids().next().unwrap();
    let first_values = field.block_values(first);
    let begin = || PlanetWriter::begin(Vec::new(), &header()).unwrap();

    let mut writer = begin();
    let mut field_writer = writer.begin_field(description.clone()).unwrap();
    let too_few = Values::I16(vec![0; first_values.len() - 1]);
    assert_refused(field_writer.write_block(&too_few));
    let of_another_type = Values::U16(vec![0; first_values.len()]);
    assert_refused(field_writer.write_block(&of_another_type));
    field_writer.write_block(&first_values).unwrap();
    assert_refused(field_writer.write_every_block(|_| Ok(first_values.clone())));
    for _ in 1..description.blocks.block_count() {
        field_writer.write_block(&first_values).unwrap();
    }
    assert_refused(field_writer.write_block(&first_values));
    field_writer.finish().unwrap();

    let mut writer = begin();
    let mut short = writer.begin_field(description.clone()).unwrap();
    short.write_block(&first_values).unwrap();
    assert_refused(short.finish());
}

#[test]
fn a_field_of_more_layers_than_a_blocks_piece_holds_is_refused_before_it_is_opened() {
    let grid = CubeGrid::new(MAX_BLOCK_SIDE);
    let layers_past_a_piece = (u32::MAX / (MAX_BLOCK_SIDE * MAX_BLOCK_SIDE)) + 1;
    let too_many_layers = FieldDescription {
        layer_count: layers_past_a_piece,
        ..FieldDescription::plain("huge", grid, StoredType::U8).with_block_side(MAX_BLOCK_SIDE)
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
    let open_with = |pieces: &[DeflatedPiece]| {
        FieldReader::open(
            file_of_pieces("elevation", description.clone(), pieces, &[]),
            "elevation",
        )
    };
    open_with(&pieces).unwrap().unwrap();

    assert_refused(open_with(&pieces[1..]));
    assert_refused(open_with(&[pieces.clone(), pieces[..1].to_vec()].concat()));

    let mut shorter_block = pieces.clone();
    shorter_block[2].inflated_len -= 1;
    assert_refused(open_with(&shorter_block));
}

#[test]
fn pieces_longer_in_the_file_than_their_lengths_say_are_refused_at_open() {
    let field = elevation();
    let description = field.description().encode().unwrap();
    let file = file_of_pieces("elevation", description, &pieces_of(&field), &[0; 3]);
    assert_refused(FieldReader::open(file, "elevation"));
}

#[test]
fn a_field_that_says_it_holds_more_than_its_bytes_could_inflate_to_is_not_made_room_for() {
    let grid = CubeGrid::new(MAX_BLOCK_SIDE);
    let description =
        FieldDescription::plain("huge", grid, StoredType::U8).with_block_side(MAX_BLOCK_SIDE);
    let one_byte = DeflatedPiece {
        deflated: vec![0],
        inflated_len: description.block_len_bytes().unwrap(),
    };
    let pieces = vec![one_byte; description.blocks.block_count()];
    let file = file_of_pieces("huge", description.encode().unwrap(), &pieces, &[]);
    let reader = FieldReader::open(file.clone(), "huge").unwrap().unwrap();
    let refusal = |result: io::Result<Field>| result.unwrap_err().to_string();
    assert_eq!(refusal(reader.read_field()), read::OVER_INFLATION_LIMIT);
    let mut planet = PlanetReader::open(Cursor::new(file)).unwrap();
    assert_eq!(
        refusal(planet.read_field("huge").map(Option::unwrap)),
        read::OVER_INFLATION_LIMIT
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
