//! A field of a `.wp` file: one value for each sample of a grid of its own, in one layer or
//! several, with everything a reader needs to read it said beside it in the file's directory.

use std::io;

use crate::bytes::{ByteReader, decode_numbers, encode_text, malformed};
use crate::cube::{CubeGrid, Face};

/// The number type a field's values are stored as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredType {
    U8,
    I16,
    U16,
    F32,
}

impl StoredType {
    const ALL: [StoredType; 4] = [
        StoredType::U8,
        StoredType::I16,
        StoredType::U16,
        StoredType::F32,
    ];

    pub fn size_bytes(self) -> usize {
        match self {
            StoredType::U8 => size_of::<u8>(),
            StoredType::I16 => size_of::<i16>(),
            StoredType::U16 => size_of::<u16>(),
            StoredType::F32 => size_of::<f32>(),
        }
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
    pub grid: CubeGrid,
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
    /// One layer of a measure stored as it is, with no data value and no unit.
    pub fn plain(name: &str, grid: CubeGrid, stored_type: StoredType) -> FieldDescription {
        FieldDescription {
            name: name.to_owned(),
            grid,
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

    /// How many stored numbers the field holds, `usize::MAX` for more than that.
    pub fn value_count(&self) -> usize {
        usize::try_from(self.wide_value_count()).unwrap_or(usize::MAX)
    }

    /// The count of stored numbers in a type no description overflows.
    fn wide_value_count(&self) -> u128 {
        let cells_per_side = u128::from(self.grid.cells_per_side());
        Face::ALL.len() as u128 * cells_per_side * cells_per_side * u128::from(self.layer_count)
    }

    /// How many bytes the field's values take, none for a field too large for a file to hold.
    pub(crate) fn inflated_len(&self) -> Option<u64> {
        let bytes = self.wide_value_count() * self.stored_type.size_bytes() as u128;
        u64::try_from(bytes)
            .ok()
            .filter(|&len| usize::try_from(len).is_ok())
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&self.grid.cells_per_side().to_le_bytes());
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

    pub(crate) fn decode(name: &str, bytes: &[u8]) -> io::Result<FieldDescription> {
        let mut rest = ByteReader(bytes);
        let grid = CubeGrid::decode(&mut rest)?;
        let layer_count = rest.u32()?;
        let stored_type = StoredType::from_code(rest.u8()?)
            .ok_or_else(|| malformed("a field stored as no type a reader knows"))?;
        let scale = rest.f64()?;
        let offset = rest.f64()?;
        let has_no_data = rest.u8()? != 0;
        let no_data = Some(rest.f64()?).filter(|_| has_no_data);
        let unit = rest.text()?;
        let layer_names = match rest.u8()? {
            LayerNames::PLAIN_CODE => LayerNames::Plain,
            LayerNames::YEAR_CODE => LayerNames::Year {
                first_start_year_fraction: rest.f64()?,
            },
            LayerNames::NAMED_CODE => LayerNames::Named(decode_texts(&mut rest)?),
            _ => return Err(malformed("a field whose layers no reader knows")),
        };
        let category_names = decode_texts(&mut rest)?;
        if !rest.is_empty() {
            return Err(malformed("a field's description holds more than a field's"));
        }
        FieldDescription {
            name: name.to_owned(),
            grid,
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

    /// Refuses a field that names more or fewer layers than it holds, and one too large for a
    /// file to hold.
    pub(crate) fn validate(self) -> io::Result<FieldDescription> {
        if self.inflated_len().is_none() {
            return Err(malformed("a field too large to store"));
        }
        match &self.layer_names {
            LayerNames::Named(names) if names.len() != self.layer_count as usize => Err(malformed(
                "a field names more or fewer layers than it holds",
            )),
            _ => Ok(self),
        }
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

/// A field's stored numbers, layer after layer, each in grid order.
#[derive(Clone, Debug, PartialEq)]
pub enum Values {
    U8(Vec<u8>),
    I16(Vec<i16>),
    U16(Vec<u16>),
    F32(Vec<f32>),
}

impl Values {
    pub fn stored_type(&self) -> StoredType {
        match self {
            Values::U8(_) => StoredType::U8,
            Values::I16(_) => StoredType::I16,
            Values::U16(_) => StoredType::U16,
            Values::F32(_) => StoredType::F32,
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Values::U8(values) => values.len(),
            Values::I16(values) => values.len(),
            Values::U16(values) => values.len(),
            Values::F32(values) => values.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A stored number before its field's scale and offset are applied.
    pub fn raw_value(&self, index: usize) -> f64 {
        match self {
            Values::U8(values) => f64::from(values[index]),
            Values::I16(values) => f64::from(values[index]),
            Values::U16(values) => f64::from(values[index]),
            Values::F32(values) => f64::from(values[index]),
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
        }
    }

    pub(crate) fn decode(stored_type: StoredType, bytes: &[u8]) -> Values {
        match stored_type {
            StoredType::U8 => Values::U8(bytes.to_vec()),
            StoredType::I16 => Values::I16(decode_numbers(bytes, i16::from_le_bytes)),
            StoredType::U16 => Values::U16(decode_numbers(bytes, u16::from_le_bytes)),
            StoredType::F32 => Values::F32(decode_numbers(bytes, f32::from_le_bytes)),
        }
    }
}

/// A field with its values.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    description: FieldDescription,
    values: Values,
}

impl Field {
    /// A field of these values, refusing values that are not of the type the description
    /// stores, do not fill its grid in every layer, or whose named layers are not as many as
    /// it holds.
    pub fn new(description: FieldDescription, values: Values) -> io::Result<Field> {
        let description = description.validate()?;
        if values.stored_type() != description.stored_type {
            return Err(malformed("a field's values are not of the type it stores"));
        }
        if values.len() != description.value_count() {
            return Err(malformed("a field does not fill the grid it names"));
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

    /// The value at a sample of one layer, none where the sample stores no data. Panics for a
    /// layer or a sample the field does not have.
    pub fn value(&self, layer: usize, sample: usize) -> Option<f64> {
        let samples_per_layer = self.description.grid.sample_count();
        assert!(sample < samples_per_layer, "a field has no sample {sample}");
        assert!(
            layer < self.description.layer_count as usize,
            "a field has no layer {layer}"
        );
        let raw = self.values.raw_value(layer * samples_per_layer + sample);
        let is_no_data = self
            .description
            .no_data
            .is_some_and(|no_data| raw == no_data || (raw.is_nan() && no_data.is_nan()));
        (!is_no_data).then(|| raw * self.description.scale + self.description.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_description_of_a_field_too_large_to_store_is_refused() {
        let huge = FieldDescription {
            layer_count: u32::MAX,
            ..FieldDescription::plain("huge", CubeGrid::new(u32::MAX), StoredType::F32)
        };
        let decoded = FieldDescription::decode("huge", &huge.encode().unwrap());
        assert_eq!(
            decoded.err().map(|error| error.kind()),
            Some(io::ErrorKind::InvalidData)
        );
        assert!(Field::new(huge, Values::F32(Vec::new())).is_err());
    }

    #[test]
    fn a_description_cut_short_or_of_a_type_or_layers_no_reader_knows_is_refused() {
        let refused = |bytes: &[u8]| {
            FieldDescription::decode("field", bytes)
                .err()
                .map(|error| error.kind())
                == Some(io::ErrorKind::InvalidData)
        };
        let description = FieldDescription {
            layer_count: 2,
            layer_names: LayerNames::Named(vec!["gold".to_owned(), "tin".to_owned()]),
            ..FieldDescription::plain("field", CubeGrid::new(4), StoredType::U16)
        };
        let bytes = description.encode().unwrap();
        assert_eq!(
            FieldDescription::decode("field", &bytes).unwrap(),
            description
        );
        assert!((0..bytes.len()).all(|len| refused(&bytes[..len])));

        assert!(refused(&[bytes.clone(), vec![0]].concat()));
        let mut no_cells = bytes.clone();
        no_cells[..size_of::<u32>()].fill(0);
        assert!(refused(&no_cells));

        let type_code_offset = 2 * size_of::<u32>();
        let mut unknown_type = bytes.clone();
        unknown_type[type_code_offset] = StoredType::ALL.len() as u8 + 1;
        assert!(refused(&unknown_type));

        let plain = FieldDescription::plain("field", CubeGrid::new(4), StoredType::U16)
            .encode()
            .unwrap();
        let layer_names_code_offset = plain.len() - 1 - size_of::<u16>();
        let mut unknown_layers = plain;
        unknown_layers[layer_names_code_offset] = u8::MAX;
        assert!(refused(&unknown_layers));
    }
}
