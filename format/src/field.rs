//! A field of a `.wp` file: one value for each sample of a grid of its own, in one layer or
//! several, with everything a reader needs to read it said beside it in the file's directory.
//!
//! A field is stored in blocks, the squares its grid is cut into by the same rule as the
//! ground's (`blocks`), each block's values in every layer deflated together as one piece. A reader
//! takes a block or a tile at a time ([`FieldReader`]) or the field whole ([`Field`]).

mod read;
mod write;

#[cfg(test)]
pub(crate) mod tests;

use std::io;

use crate::blocks::{BlockId, BlockLayout};
use crate::bytes::{ByteReader, decode_numbers, encode_text, malformed};
use crate::cube::{CubeGrid, Face};

pub use read::{FieldPatch, FieldReader};
pub use write::FieldWriter;

/// The number type a field's values are stored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredType {
    U8,
    I16,
    U16,
    F32,
    U32,
}

impl StoredType {
    const ALL: [StoredType; 5] = [
        StoredType::U8,
        StoredType::I16,
        StoredType::U16,
        StoredType::F32,
        StoredType::U32,
    ];

    pub fn size_bytes(self) -> usize {
        match self {
            StoredType::U8 => size_of::<u8>(),
            StoredType::I16 => size_of::<i16>(),
            StoredType::U16 => size_of::<u16>(),
            StoredType::U32 => size_of::<u32>(),
            StoredType::F32 => size_of::<f32>(),
        }
    }

    /// The least and the greatest number the type stores.
    fn range(self) -> (f64, f64) {
        match self {
            StoredType::U8 => (f64::from(u8::MIN), f64::from(u8::MAX)),
            StoredType::I16 => (f64::from(i16::MIN), f64::from(i16::MAX)),
            StoredType::U16 => (f64::from(u16::MIN), f64::from(u16::MAX)),
            StoredType::U32 => (f64::from(u32::MIN), f64::from(u32::MAX)),
            StoredType::F32 => (f64::from(f32::MIN), f64::from(f32::MAX)),
        }
    }

    fn is_whole(self) -> bool {
        self != StoredType::F32
    }

    /// The number this type stores for a value in a field of this scale, offset and number for
    /// no data. [`FieldDescription::stored_number_of`] says what it gives.
    pub fn stored_number_of(
        self,
        value: Option<f64>,
        scale: f64,
        offset: f64,
        no_data: Option<f64>,
    ) -> f64 {
        let Some(value) = value.filter(|value| !value.is_nan()) else {
            return no_data
                .expect("a field with no number for no data cannot store a value not known");
        };
        let stored_number = (value - offset) / scale;
        if !self.is_whole() {
            return stored_number;
        }
        let (mut min_stored, mut max_stored) = self.range();
        if no_data == Some(min_stored) {
            min_stored += 1.0;
        }
        if no_data == Some(max_stored) {
            max_stored -= 1.0;
        }
        stored_number.round().clamp(min_stored, max_stored)
    }

    fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|&stored_type| stored_type == self)
            .expect("every type is in ALL") as u8
            + 1
    }

    fn from_code(code: u8) -> Option<StoredType> {
        Self::ALL.get(usize::from(code).checked_sub(1)?).copied()
    }
}

/// What a field's layers are.
#[derive(Clone, Debug, PartialEq)]
pub enum LayerNames {
    /// Layers in order and nothing more.
    Plain,
    /// Equal parts of a year, the first beginning this fraction of a year after the northern
    /// winter solstice.
    Year { first_start_year_fraction: f64 },
    /// Each layer by its name.
    Named(Vec<String>),
}

impl LayerNames {
    const PLAIN_CODE: u8 = 0;
    const YEAR_CODE: u8 = 1;
    const NAMED_CODE: u8 = 2;
}

/// What the directory says of a field.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldDescription {
    pub name: String,
    /// The field's grid and the blocks it is stored in.
    pub blocks: BlockLayout,
    pub layer_count: u32,
    pub stored_type: StoredType,
    /// A sample's value is its stored number times `scale` plus `offset`.
    pub scale: f64,
    pub offset: f64,
    /// The stored number that means no data, if any does.
    pub no_data: Option<f64>,
    pub unit: String,
    pub layer_names: LayerNames,
    /// For a field of categories, the name of each stored number from 1 up. Empty for a
    /// measure.
    pub category_names: Vec<String>,
}

impl FieldDescription {
    /// One layer of a measure stored as it is, with no data value and no unit, in the blocks a
    /// grid is given unless it says otherwise.
    pub fn plain(name: &str, grid: CubeGrid, stored_type: StoredType) -> FieldDescription {
        FieldDescription {
            name: name.to_owned(),
            blocks: BlockLayout::new(grid),
            layer_count: 1,
            stored_type,
            scale: 1.0,
            offset: 0.0,
            no_data: None,
            unit: String::new(),
            layer_names: LayerNames::Plain,
            category_names: Vec::new(),
        }
    }

    /// One layer of a measure in a unit, a sample's value its stored number times `scale`, with
    /// a stored number that means no data, in the blocks a grid is given unless it says
    /// otherwise.
    pub fn measure(
        name: &str,
        grid: CubeGrid,
        stored_type: StoredType,
        unit: &str,
        scale: f64,
        no_data: f64,
    ) -> FieldDescription {
        FieldDescription {
            scale,
            no_data: Some(no_data),
            unit: unit.to_owned(),
            ..FieldDescription::plain(name, grid, stored_type)
        }
    }

    /// The same field cut into blocks of another side.
    pub fn with_block_side(self, block_side: u32) -> FieldDescription {
        FieldDescription {
            blocks: self.blocks.with_block_side(block_side),
            ..self
        }
    }

    pub fn grid(&self) -> CubeGrid {
        self.blocks.grid
    }

    /// How many stored numbers the field holds, `usize::MAX` for more than that.
    pub fn value_count(&self) -> usize {
        usize::try_from(self.wide_value_count()).unwrap_or(usize::MAX)
    }

    /// How many stored numbers one block holds, every layer together, `usize::MAX` for more
    /// than that.
    pub fn block_value_count(&self) -> usize {
        usize::try_from(self.wide_block_value_count()).unwrap_or(usize::MAX)
    }

    /// The count of stored numbers in a type no description overflows.
    fn wide_value_count(&self) -> u128 {
        let cells_per_side = u128::from(self.grid().cells_per_side());
        Face::ALL.len() as u128 * cells_per_side * cells_per_side * u128::from(self.layer_count)
    }

    /// The count of a block's stored numbers in a type no description overflows.
    fn wide_block_value_count(&self) -> u128 {
        u128::from(self.blocks.block_side).pow(2) * u128::from(self.layer_count)
    }

    /// How many stored numbers the field holds, refusing one whose values held whole are more
    /// bytes than memory counts.
    fn whole_value_count(&self) -> io::Result<usize> {
        usize::try_from(self.wide_value_count() * self.stored_type.size_bytes() as u128)
            .map(|_| self.value_count())
            .map_err(|_| malformed("a field too large to hold whole"))
    }

    /// How many bytes a block's piece inflates to, none for more than a piece's length says.
    pub(crate) fn block_len_bytes(&self) -> Option<u32> {
        u32::try_from(self.wide_block_value_count() * self.stored_type.size_bytes() as u128).ok()
    }

    /// The value a stored number stands for, none for the number that means no data.
    pub fn value_of(&self, stored_number: f64) -> Option<f64> {
        let is_no_data = self.no_data.is_some_and(|no_data| {
            stored_number == no_data || (stored_number.is_nan() && no_data.is_nan())
        });
        (!is_no_data).then(|| stored_number * self.scale + self.offset)
    }

    /// The stored number that stands for a value, the reverse of [`Self::value_of`]: the
    /// nearest the stored type holds that does not mean no data. No value, and one that is not
    /// a number, give the number that means no data. Panics for those in a field with no such
    /// number.
    pub fn stored_number_of(&self, value: Option<f64>) -> f64 {
        self.stored_type
            .stored_number_of(value, self.scale, self.offset, self.no_data)
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.blocks.encode(&mut bytes);
        bytes.extend_from_slice(&self.layer_count.to_le_bytes());
        bytes.push(self.stored_type.code());
        bytes.extend_from_slice(&self.scale.to_le_bytes());
        bytes.extend_from_slice(&self.offset.to_le_bytes());
        bytes.push(u8::from(self.no_data.is_some()));
        bytes.extend_from_slice(&self.no_data.unwrap_or(0.0).to_le_bytes());
        encode_text(&mut bytes, &self.unit)?;
        match &self.layer_names {
            LayerNames::Plain => bytes.push(LayerNames::PLAIN_CODE),
            LayerNames::Year {
                first_start_year_fraction,
            } => {
                bytes.push(LayerNames::YEAR_CODE);
                bytes.extend_from_slice(&first_start_year_fraction.to_le_bytes());
            }
            LayerNames::Named(names) => {
                bytes.push(LayerNames::NAMED_CODE);
                encode_texts(&mut bytes, names)?;
            }
        }
        encode_texts(&mut bytes, &self.category_names)?;
        Ok(bytes)
    }

    /// The description these bytes begin with. What follows it is left unread: how long each
    /// block's piece is.
    pub(crate) fn decode(name: &str, from: &mut ByteReader<'_>) -> io::Result<FieldDescription> {
        let blocks = BlockLayout::decode(from)?;
        let layer_count = from.u32()?;
        let stored_type = StoredType::from_code(from.u8()?)
            .ok_or_else(|| malformed("a field stored as no type a reader knows"))?;
        let scale = from.f64()?;
        let offset = from.f64()?;
        let has_no_data = from.u8()? != 0;
        let no_data = Some(from.f64()?).filter(|_| has_no_data);
        let unit = from.text()?;
        let layer_names = match from.u8()? {
            LayerNames::PLAIN_CODE => LayerNames::Plain,
            LayerNames::YEAR_CODE => LayerNames::Year {
                first_start_year_fraction: from.f64()?,
            },
            LayerNames::NAMED_CODE => LayerNames::Named(decode_texts(from)?),
            _ => return Err(malformed("a field whose layers no reader knows")),
        };
        let category_names = decode_texts(from)?;
        FieldDescription {
            name: name.to_owned(),
            blocks,
            layer_count,
            stored_type,
            scale,
            offset,
            no_data,
            unit,
            layer_names,
            category_names,
        }
        .validate()
    }

    /// Refuses a field whose blocks do not cut its grid, one of more layers than a block's
    /// piece holds, one that names more or fewer layers than it holds, and a year that begins
    /// at no number.
    pub(crate) fn validate(self) -> io::Result<FieldDescription> {
        self.blocks.validate()?;
        if self.block_len_bytes().is_none() {
            return Err(malformed(
                "a field of more layers than a block's piece holds",
            ));
        }
        match &self.layer_names {
            LayerNames::Named(names) if names.len() != self.layer_count as usize => Err(malformed(
                "a field names more or fewer layers than it holds",
            )),
            LayerNames::Year {
                first_start_year_fraction,
            } if !first_start_year_fraction.is_finite() => {
                Err(malformed("a field's year begins at no fraction of a year"))
            }
            _ => Ok(self),
        }
    }

    /// Where a block's values stand among the whole field's: layer after layer, each the
    /// block's cells in the block's order.
    fn block_value_indices(&self, block: BlockId) -> impl Iterator<Item = usize> + use<> {
        let blocks = self.blocks;
        let samples_per_layer = blocks.grid.sample_count();
        (0..self.layer_count as usize).flat_map(move |layer| {
            blocks.block_cells(block).map(move |(row, column)| {
                layer * samples_per_layer + blocks.grid.sample_index(block.face, row, column)
            })
        })
    }
}

fn encode_texts(into: &mut Vec<u8>, texts: &[String]) -> io::Result<()> {
    let count = u16::try_from(texts.len()).map_err(|_| malformed("too many names to store"))?;
    into.extend_from_slice(&count.to_le_bytes());
    texts.iter().try_for_each(|text| encode_text(into, text))
}

fn decode_texts(from: &mut ByteReader<'_>) -> io::Result<Vec<String>> {
    (0..from.u16()?).map(|_| from.text()).collect()
}

/// Stored numbers of one type: a whole field's, layer after layer, each in grid order, or one
/// block's, layer after layer, each in the block's order.
#[derive(Clone, Debug, PartialEq)]
pub enum Values {
    U8(Vec<u8>),
    I16(Vec<i16>),
    U16(Vec<u16>),
    F32(Vec<f32>),
    U32(Vec<u32>),
}

impl Values {
    /// This many values of a type, each nought.
    pub(crate) fn zeroed(stored_type: StoredType, len: usize) -> Values {
        match stored_type {
            StoredType::U8 => Values::U8(vec![0; len]),
            StoredType::I16 => Values::I16(vec![0; len]),
            StoredType::U16 => Values::U16(vec![0; len]),
            StoredType::U32 => Values::U32(vec![0; len]),
            StoredType::F32 => Values::F32(vec![0.0; len]),
        }
    }

    pub fn stored_type(&self) -> StoredType {
        match self {
            Values::U8(_) => StoredType::U8,
            Values::I16(_) => StoredType::I16,
            Values::U16(_) => StoredType::U16,
            Values::U32(_) => StoredType::U32,
            Values::F32(_) => StoredType::F32,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Values::U8(values) => values.len(),
            Values::I16(values) => values.len(),
            Values::U16(values) => values.len(),
            Values::U32(values) => values.len(),
            Values::F32(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A stored number, before its field's scale and offset are applied.
    pub fn stored_number(&self, index: usize) -> f64 {
        match self {
            Values::U8(values) => f64::from(values[index]),
            Values::I16(values) => f64::from(values[index]),
            Values::U16(values) => f64::from(values[index]),
            Values::U32(values) => f64::from(values[index]),
            Values::F32(values) => f64::from(values[index]),
        }
    }

    /// The values at these places, in the places' order.
    pub fn gather(&self, indices: impl Iterator<Item = usize>) -> Values {
        match self {
            Values::U8(values) => Values::U8(indices.map(|index| values[index]).collect()),
            Values::I16(values) => Values::I16(indices.map(|index| values[index]).collect()),
            Values::U16(values) => Values::U16(indices.map(|index| values[index]).collect()),
            Values::U32(values) => Values::U32(indices.map(|index| values[index]).collect()),
            Values::F32(values) => Values::F32(indices.map(|index| values[index]).collect()),
        }
    }

    /// Sets the values at these places to another's values, in order. Panics for values of
    /// another type.
    fn scatter(&mut self, indices: impl Iterator<Item = usize>, source: &Values) {
        fn set<T: Copy>(into: &mut [T], indices: impl Iterator<Item = usize>, numbers: &[T]) {
            indices
                .zip(numbers)
                .for_each(|(index, &number)| into[index] = number);
        }
        match (self, source) {
            (Values::U8(into), Values::U8(numbers)) => set(into, indices, numbers),
            (Values::I16(into), Values::I16(numbers)) => set(into, indices, numbers),
            (Values::U16(into), Values::U16(numbers)) => set(into, indices, numbers),
            (Values::U32(into), Values::U32(numbers)) => set(into, indices, numbers),
            (Values::F32(into), Values::F32(numbers)) => set(into, indices, numbers),
            _ => panic!("values of two types"),
        }
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        match self {
            Values::U8(values) => values.clone(),
            Values::I16(values) => values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
            Values::U16(values) => values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
            Values::F32(values) => values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
            Values::U32(values) => values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect(),
        }
    }

    pub(crate) fn decode(stored_type: StoredType, bytes: &[u8]) -> Values {
        match stored_type {
            StoredType::U8 => Values::U8(bytes.to_vec()),
            StoredType::I16 => Values::I16(decode_numbers(bytes, i16::from_le_bytes)),
            StoredType::U16 => Values::U16(decode_numbers(bytes, u16::from_le_bytes)),
            StoredType::U32 => Values::U32(decode_numbers(bytes, u32::from_le_bytes)),
            StoredType::F32 => Values::F32(decode_numbers(bytes, f32::from_le_bytes)),
        }
    }
}

/// A field with its values, held whole.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    description: FieldDescription,
    values: Values,
}

impl Field {
    /// A field of these values, layer after layer, each in grid order, refusing values that are
    /// not of the type the description stores, do not fill its grid in every layer, or whose
    /// named layers are not as many as it holds.
    pub fn new(description: FieldDescription, values: Values) -> io::Result<Field> {
        let description = description.validate()?;
        let value_count = description.whole_value_count()?;
        if values.stored_type() != description.stored_type {
            return Err(malformed("a field's values are not of the type it stores"));
        }
        if values.len() != value_count {
            return Err(malformed("a field does not fill the grid it names"));
        }
        Ok(Field {
            description,
            values,
        })
    }

    /// The field whose blocks hold these values, asked for block by block in the blocks' order.
    pub(crate) fn from_blocks(
        description: FieldDescription,
        mut block_values: impl FnMut(BlockId) -> io::Result<Values>,
    ) -> io::Result<Field> {
        let value_count = description.whole_value_count()?;
        let mut values = Values::zeroed(description.stored_type, value_count);
        for block in description.blocks.block_ids() {
            values.scatter(
                description.block_value_indices(block),
                &block_values(block)?,
            );
        }
        Ok(Field {
            description,
            values,
        })
    }

    /// What the field is, as its values were checked against.
    pub fn description(&self) -> &FieldDescription {
        &self.description
    }

    pub fn values(&self) -> &Values {
        &self.values
    }

    /// One block's values as the file stores them: layer after layer, each the block's cells
    /// in the block's order.
    pub fn block_values(&self, block: BlockId) -> Values {
        self.values
            .gather(self.description.block_value_indices(block))
    }

    /// The value at a sample of one layer, none where the sample stores no data. Panics for a
    /// layer or a sample the field does not have.
    pub fn value(&self, layer: usize, sample: usize) -> Option<f64> {
        let samples_per_layer = self.description.grid().sample_count();
        assert!(sample < samples_per_layer, "a field has no sample {sample}");
        assert!(
            layer < self.description.layer_count as usize,
            "a field has no layer {layer}"
        );
        self.description.value_of(
            self.values
                .stored_number(layer * samples_per_layer + sample),
        )
    }
}
