//! Columns of a planet: what lies under each cell from the top down, in true order, as strata,
//! with how the column is bent under its loads and how eroded its top is.
//!
//! Columns are held as how many strata each has, then every stratum's values as arrays side by
//! side, then every column's own state the same way, which is also how a piece of the file
//! stores them (`ground`). Where each column starts is summed once from the counts, so any column
//! is read without the columns before it. A value not known is stored as nought where it is a
//! number from a list and as not a number where it is a measure.

use std::collections::HashSet;
use std::io;
use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use crate::bytes::{ByteReader, decode_numbers, encode_text, malformed};
use crate::material::{Event, Form, Material, Setting};

/// The most strata one column holds, what a byte counts.
pub const MAX_STRATA: usize = u8::MAX as usize;

const AXIS_BYTES: usize = size_of::<[f32; 3]>();

/// The bytes a stratum takes stored: its material, form, traits, setting and event a byte each,
/// its thickness, age, event age and two strains an `f32` each, its strain's axis, and its
/// bed a `u32`.
pub(crate) const STRATUM_BYTES: usize =
    5 * size_of::<u8>() + 5 * size_of::<f32>() + AXIS_BYTES + size_of::<u32>();

/// The bytes a column's own state takes stored: its two curvatures, how much is eroded and how
/// fast an `f32` each, and its bend's axis.
pub(crate) const COLUMN_STATE_BYTES: usize = 4 * size_of::<f32>() + AXIS_BYTES;

/// The bits a trait takes in a stored byte.
const TRAIT_BITS: u32 = 2;

/// How stony, how rich in carbon and how rusted a stratum is, each from nought to
/// [`Traits::MAX`], with a fourth amount kept for later.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traits {
    pub stony: u8,
    pub carbon: u8,
    pub rust: u8,
    pub spare: u8,
}

impl Traits {
    pub const MAX: u8 = (1 << TRAIT_BITS) - 1;

    const CARBON_SHIFT: u32 = TRAIT_BITS;
    const RUST_SHIFT: u32 = 2 * TRAIT_BITS;
    const SPARE_SHIFT: u32 = 3 * TRAIT_BITS;

    /// The byte the traits are stored as, [`TRAIT_BITS`] each from the lowest: stony, carbon,
    /// rust, spare. An amount over [`Traits::MAX`] is stored as that.
    fn to_byte(self) -> u8 {
        let amount = |amount: u8| amount.min(Self::MAX);
        amount(self.stony)
            | amount(self.carbon) << Self::CARBON_SHIFT
            | amount(self.rust) << Self::RUST_SHIFT
            | amount(self.spare) << Self::SPARE_SHIFT
    }

    /// The traits a stored byte holds.
    pub fn from_byte(byte: u8) -> Traits {
        let amount = |shift: u32| byte >> shift & Self::MAX;
        Traits {
            stony: amount(0),
            carbon: amount(Self::CARBON_SHIFT),
            rust: amount(Self::RUST_SHIFT),
            spare: amount(Self::SPARE_SHIFT),
        }
    }
}

/// Which traits a file records. A trait it does not record is nought in every stratum, whatever
/// was pushed and whatever the file's bytes hold, and says nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RecordedTraits {
    pub stony: bool,
    pub carbon: bool,
    pub rust: bool,
}

impl RecordedTraits {
    const STONY_BIT: u8 = 1;
    const CARBON_BIT: u8 = 2;
    const RUST_BIT: u8 = 4;

    pub(crate) fn to_byte(self) -> u8 {
        u8::from(self.stony) * Self::STONY_BIT
            | u8::from(self.carbon) * Self::CARBON_BIT
            | u8::from(self.rust) * Self::RUST_BIT
    }

    pub(crate) fn from_byte(byte: u8) -> RecordedTraits {
        RecordedTraits {
            stony: byte & Self::STONY_BIT != 0,
            carbon: byte & Self::CARBON_BIT != 0,
            rust: byte & Self::RUST_BIT != 0,
        }
    }

    /// The bits of a stored traits byte that hold a recorded trait or the spare amount.
    fn stored_bits(self) -> u8 {
        let all = Traits {
            stony: Traits::MAX,
            carbon: Traits::MAX,
            rust: Traits::MAX,
            spare: Traits::MAX,
        };
        let amount = |recorded: bool, amount: u8| if recorded { amount } else { 0 };
        Traits {
            stony: amount(self.stony, all.stony),
            carbon: amount(self.carbon, all.carbon),
            rust: amount(self.rust, all.rust),
            spare: all.spare,
        }
        .to_byte()
    }
}

/// How far a stratum has been shortened or stretched in the plane of its layering since it was
/// laid: the natural log of its length when laid over its length now, along its axis and across
/// it, more than nought shortened and less stretched, and the axis, the direction it was
/// shortened most in, of length one lying in the ground in the planet's own frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strain {
    pub log_shortening_along: f32,
    pub log_shortening_across: f32,
    pub axis: [f32; 3],
}

/// How a column's plate is bent under its loads: its curvature measured along its axis and
/// across it, more than nought arched up and less sagged down, and the axis, the direction the
/// bend is sharper in, of length one lying in the ground in the planet's own frame. The crest or
/// trough of the sharper bend runs across the axis.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bend {
    pub curvature_along_per_m: f32,
    pub curvature_across_per_m: f32,
    pub axis: [f32; 3],
}

/// One stratum of a column. Anything not known is none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stratum {
    pub material: Option<Material>,
    pub form: Option<Form>,
    pub traits: Traits,
    /// The cell's average for loose ground and soil. None for a last stratum that reaches down
    /// no one knows how far.
    pub thickness_m: Option<f32>,
    /// How long before the planet's present it was laid, in millions of years.
    pub age_my: Option<f32>,
    pub setting: Option<Setting>,
    pub event: Option<Event>,
    /// How long before the planet's present its event was.
    pub event_age_my: Option<f32>,
    pub strain: Option<Strain>,
    /// The bed the stratum is what is left of under this cell. Two strata of one planet with
    /// the same number are one bed, whatever cells they lie under and however much of it
    /// each has left. None for what is no bed: ice, soil and loose ground.
    pub bed: Option<NonZeroU32>,
}

/// What a column holds beside its strata.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ColumnState {
    pub bend: Option<Bend>,
    /// How much rock has been taken off the top since the rock now at the top was last covered.
    pub eroded_thickness_m: Option<f32>,
    /// How fast the top is being taken off at the planet's present.
    pub erosion_rate_m_per_my: Option<f32>,
}

/// Whether a stored number, from 1, is one a list of a planet's names marks.
fn is_listed(marks: &[bool], number: u8) -> bool {
    usize::from(number)
        .checked_sub(1)
        .and_then(|index| marks.get(index))
        .copied()
        .unwrap_or(false)
}

/// The names a planet numbers its materials and its forms by, the first of each being number 1
/// and nought being not known.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameTable {
    materials: Vec<String>,
    forms: Vec<String>,
    /// The planet's number for each material in [`Material::ALL`], nought for one the planet
    /// does not name.
    material_numbers: Vec<u8>,
    /// The planet's number for each form in [`Form::ALL`], nought for one it does not name.
    form_numbers: Vec<u8>,
    /// Whether each of the planet's forms is ice or snow.
    form_is_ice: Vec<bool>,
    /// Whether each of the planet's forms is air's.
    form_is_gas: Vec<bool>,
}

impl NameTable {
    /// These names in this order, refusing more of either than a byte numbers, a name that is
    /// empty and a name listed twice, which would give one material two numbers.
    pub fn new(materials: Vec<String>, forms: Vec<String>) -> io::Result<NameTable> {
        if materials.len() > usize::from(u8::MAX) || forms.len() > usize::from(u8::MAX) {
            return Err(malformed("more names in one planet than a byte numbers"));
        }
        for names in [&materials, &forms] {
            let distinct: HashSet<&str> = names.iter().map(String::as_str).collect();
            if distinct.len() != names.len() || distinct.contains("") {
                return Err(malformed("a name that is empty or listed twice"));
            }
        }
        let number_of = |names: &[String], name: &str| {
            names
                .iter()
                .position(|known| known == name)
                .map_or(0, |index| index as u8 + 1)
        };
        let material_numbers = Material::ALL
            .iter()
            .map(|material| number_of(&materials, material.name()))
            .collect();
        let form_numbers = Form::ALL
            .iter()
            .map(|form| number_of(&forms, form.name()))
            .collect();
        let forms_that = |is: fn(Form) -> bool| {
            forms
                .iter()
                .map(|name| Form::from_name(name).is_some_and(is))
                .collect()
        };
        let (form_is_ice, form_is_gas) = (forms_that(Form::is_ice), forms_that(Form::is_gas));
        Ok(NameTable {
            materials,
            forms,
            material_numbers,
            form_numbers,
            form_is_ice,
            form_is_gas,
        })
    }

    /// Every material and every form this crate knows, in its own order. The crate's lists
    /// are kept short enough for one table to number, 255 of each at most.
    pub fn known() -> NameTable {
        let materials = Material::ALL
            .iter()
            .map(|material| material.name().to_owned())
            .collect();
        let forms = Form::ALL
            .iter()
            .map(|form| form.name().to_owned())
            .collect();
        NameTable::new(materials, forms).expect("the crate's lists fit a byte")
    }

    pub fn materials(&self) -> &[String] {
        &self.materials
    }

    pub fn forms(&self) -> &[String] {
        &self.forms
    }

    /// The name of a stored material number, none for nought.
    pub fn material_name(&self, number: u8) -> Option<&str> {
        self.materials
            .get(usize::from(number).checked_sub(1)?)
            .map(String::as_str)
    }

    /// The name of a stored form number, none for nought.
    pub fn form_name(&self, number: u8) -> Option<&str> {
        self.forms
            .get(usize::from(number).checked_sub(1)?)
            .map(String::as_str)
    }

    /// Whether a stored form number is ice's or snow's.
    pub fn is_ice_form(&self, form: u8) -> bool {
        is_listed(&self.form_is_ice, form)
    }

    /// Whether a stored form number is air's: the stratum is empty of rock and ice.
    pub fn is_gas_form(&self, form: u8) -> bool {
        is_listed(&self.form_is_gas, form)
    }

    fn material_number(&self, material: Material) -> io::Result<u8> {
        Some(self.material_numbers[material.index()])
            .filter(|&number| number != 0)
            .ok_or_else(|| malformed("a material the planet does not name"))
    }

    fn form_number(&self, form: Form) -> io::Result<u8> {
        Some(self.form_numbers[form.index()])
            .filter(|&number| number != 0)
            .ok_or_else(|| malformed("a form the planet does not name"))
    }

    pub(crate) fn encode(&self, into: &mut Vec<u8>) -> io::Result<()> {
        for names in [&self.materials, &self.forms] {
            into.push(names.len() as u8);
            names.iter().try_for_each(|name| encode_text(into, name))?;
        }
        Ok(())
    }

    pub(crate) fn decode(from: &mut ByteReader<'_>) -> io::Result<NameTable> {
        let mut texts = || {
            (0..from.u8()?)
                .map(|_| from.text())
                .collect::<io::Result<Vec<_>>>()
        };
        NameTable::new(texts()?, texts()?)
    }
}

/// Columns one after another, each its strata from the top down and its own state.
#[derive(Clone, Debug)]
pub struct Columns {
    recorded_traits: RecordedTraits,
    names: Arc<NameTable>,
    /// Where each column's strata begin among the strata, and one more for where the last end.
    starts: Vec<u32>,
    materials: Vec<u8>,
    forms: Vec<u8>,
    traits: Vec<u8>,
    thicknesses_m: Vec<f32>,
    ages_my: Vec<f32>,
    settings: Vec<u8>,
    events: Vec<u8>,
    event_ages_my: Vec<f32>,
    log_shortenings_along: Vec<f32>,
    log_shortenings_across: Vec<f32>,
    strain_axes: Vec<[f32; 3]>,
    beds: Vec<u32>,
    curvatures_along_per_m: Vec<f32>,
    curvatures_across_per_m: Vec<f32>,
    bend_axes: Vec<[f32; 3]>,
    eroded_thicknesses_m: Vec<f32>,
    erosion_rates_m_per_my: Vec<f32>,
}

fn none_if_nan(value: f32) -> Option<f32> {
    (!value.is_nan()).then_some(value)
}

fn nan_if_none(value: Option<f32>) -> f32 {
    value.unwrap_or(f32::NAN)
}

fn encode_floats(into: &mut Vec<u8>, values: &[f32]) {
    into.extend(values.iter().flat_map(|value| value.to_le_bytes()));
}

fn encode_axes(into: &mut Vec<u8>, axes: &[[f32; 3]]) {
    into.extend(axes.iter().flatten().flat_map(|value| value.to_le_bytes()));
}

fn decode_floats(from: &mut ByteReader<'_>, count: usize) -> io::Result<Vec<f32>> {
    let len = count
        .checked_mul(size_of::<f32>())
        .ok_or_else(|| malformed("cut short"))?;
    Ok(decode_numbers(from.bytes(len)?, f32::from_le_bytes))
}

fn decode_axes(from: &mut ByteReader<'_>, count: usize) -> io::Result<Vec<[f32; 3]>> {
    let len = count
        .checked_mul(AXIS_BYTES)
        .ok_or_else(|| malformed("cut short"))?;
    let (axes, _) = from.bytes(len)?.as_chunks::<AXIS_BYTES>();
    Ok(axes
        .iter()
        .map(|axis| {
            decode_numbers(axis, f32::from_le_bytes)
                .try_into()
                .expect("an axis of three numbers")
        })
        .collect())
}

impl Columns {
    /// No columns yet, their materials and forms numbered by these names.
    pub fn new(names: Arc<NameTable>, recorded_traits: RecordedTraits) -> Columns {
        Columns {
            recorded_traits,
            names,
            starts: vec![0],
            materials: Vec::new(),
            forms: Vec::new(),
            traits: Vec::new(),
            thicknesses_m: Vec::new(),
            ages_my: Vec::new(),
            settings: Vec::new(),
            events: Vec::new(),
            event_ages_my: Vec::new(),
            log_shortenings_along: Vec::new(),
            log_shortenings_across: Vec::new(),
            strain_axes: Vec::new(),
            beds: Vec::new(),
            curvatures_along_per_m: Vec::new(),
            curvatures_across_per_m: Vec::new(),
            bend_axes: Vec::new(),
            eroded_thicknesses_m: Vec::new(),
            erosion_rates_m_per_my: Vec::new(),
        }
    }

    /// Removes every column, keeping the room they took.
    pub fn clear(&mut self) {
        self.starts.truncate(1);
        self.materials.clear();
        self.forms.clear();
        self.traits.clear();
        self.thicknesses_m.clear();
        self.ages_my.clear();
        self.settings.clear();
        self.events.clear();
        self.event_ages_my.clear();
        self.log_shortenings_along.clear();
        self.log_shortenings_across.clear();
        self.strain_axes.clear();
        self.beds.clear();
        self.curvatures_along_per_m.clear();
        self.curvatures_across_per_m.clear();
        self.bend_axes.clear();
        self.eroded_thicknesses_m.clear();
        self.erosion_rates_m_per_my.clear();
    }

    /// Makes room for this many more columns holding this many more strata together.
    pub fn reserve(&mut self, columns: usize, strata: usize) {
        self.starts.reserve(columns);
        self.materials.reserve(strata);
        self.forms.reserve(strata);
        self.traits.reserve(strata);
        self.thicknesses_m.reserve(strata);
        self.ages_my.reserve(strata);
        self.settings.reserve(strata);
        self.events.reserve(strata);
        self.event_ages_my.reserve(strata);
        self.log_shortenings_along.reserve(strata);
        self.log_shortenings_across.reserve(strata);
        self.strain_axes.reserve(strata);
        self.beds.reserve(strata);
        self.curvatures_along_per_m.reserve(columns);
        self.curvatures_across_per_m.reserve(columns);
        self.bend_axes.reserve(columns);
        self.eroded_thicknesses_m.reserve(columns);
        self.erosion_rates_m_per_my.reserve(columns);
    }

    /// Adds the next column, its strata from the top down, refusing more strata than a column
    /// holds, a material or form the names do not list, a thickness of nought or under, and air
    /// that is the column's first or last stratum or is of no known thickness.
    pub fn push(&mut self, state: ColumnState, strata: &[Stratum]) -> io::Result<()> {
        if strata.len() > MAX_STRATA {
            return Err(malformed("more strata than a column holds"));
        }
        let is_air = |stratum: &Stratum| stratum.form.is_some_and(Form::is_gas);
        if strata.first().is_some_and(is_air) {
            return Err(malformed("a column that begins with air"));
        }
        if strata.last().is_some_and(is_air) {
            return Err(malformed("a column that ends in air"));
        }
        if strata
            .iter()
            .any(|stratum| is_air(stratum) && stratum.thickness_m.is_none())
        {
            return Err(malformed("air of no known thickness"));
        }
        let is_nought_or_under =
            |thickness_m: Option<f32>| thickness_m.is_some_and(|thickness_m| thickness_m <= 0.0);
        if strata
            .iter()
            .any(|stratum| is_nought_or_under(stratum.thickness_m))
        {
            return Err(malformed("a stratum of thickness nought or under"));
        }
        let strata_before = self.materials.len();
        let numbered = strata.iter().try_for_each(|stratum| {
            self.materials.push(
                stratum
                    .material
                    .map_or(Ok(0), |material| self.names.material_number(material))?,
            );
            self.forms.push(
                stratum
                    .form
                    .map_or(Ok(0), |form| self.names.form_number(form))?,
            );
            Ok(())
        });
        if numbered.is_err() {
            self.materials.truncate(strata_before);
            self.forms.truncate(strata_before);
            return numbered;
        }
        let stored_bits = self.recorded_traits.stored_bits();
        for stratum in strata {
            self.traits.push(stratum.traits.to_byte() & stored_bits);
            self.thicknesses_m.push(nan_if_none(stratum.thickness_m));
            self.ages_my.push(nan_if_none(stratum.age_my));
            self.settings
                .push(stratum.setting.map_or(0, Setting::number));
            self.events.push(stratum.event.map_or(0, Event::number));
            self.event_ages_my.push(nan_if_none(stratum.event_age_my));
            self.log_shortenings_along.push(nan_if_none(
                stratum.strain.map(|strain| strain.log_shortening_along),
            ));
            self.log_shortenings_across.push(nan_if_none(
                stratum.strain.map(|strain| strain.log_shortening_across),
            ));
            self.strain_axes
                .push(stratum.strain.map_or([0.0; 3], |strain| strain.axis));
            self.beds.push(stratum.bed.map_or(0, NonZeroU32::get));
        }
        self.end_column(state)
    }

    /// Adds strata to the column under way, as another's columns store them. Both must number
    /// by the same names and record the same traits.
    pub(crate) fn extend_strata(&mut self, from: &Columns, strata: Range<usize>) {
        debug_assert!(
            Arc::ptr_eq(&self.names, &from.names) || self.names == from.names,
            "strata joined across unlike names"
        );
        debug_assert!(
            self.recorded_traits == from.recorded_traits,
            "strata joined across unlike recorded traits"
        );
        self.materials
            .extend_from_slice(&from.materials[strata.clone()]);
        self.forms.extend_from_slice(&from.forms[strata.clone()]);
        self.traits.extend_from_slice(&from.traits[strata.clone()]);
        self.thicknesses_m
            .extend_from_slice(&from.thicknesses_m[strata.clone()]);
        self.ages_my
            .extend_from_slice(&from.ages_my[strata.clone()]);
        self.settings
            .extend_from_slice(&from.settings[strata.clone()]);
        self.events.extend_from_slice(&from.events[strata.clone()]);
        self.event_ages_my
            .extend_from_slice(&from.event_ages_my[strata.clone()]);
        self.log_shortenings_along
            .extend_from_slice(&from.log_shortenings_along[strata.clone()]);
        self.log_shortenings_across
            .extend_from_slice(&from.log_shortenings_across[strata.clone()]);
        self.strain_axes
            .extend_from_slice(&from.strain_axes[strata.clone()]);
        self.beds.extend_from_slice(&from.beds[strata]);
    }

    /// Ends the column under way with its own state, refusing more strata than a column or
    /// all the columns together hold.
    pub(crate) fn end_column(&mut self, state: ColumnState) -> io::Result<()> {
        let start = *self.starts.last().expect("there is always a first start") as usize;
        if self.materials.len() - start > MAX_STRATA {
            return Err(malformed("more strata than a column holds"));
        }
        let end = u32::try_from(self.materials.len())
            .map_err(|_| malformed("more strata than columns held together count"))?;
        self.starts.push(end);
        self.curvatures_along_per_m.push(nan_if_none(
            state.bend.map(|bend| bend.curvature_along_per_m),
        ));
        self.curvatures_across_per_m.push(nan_if_none(
            state.bend.map(|bend| bend.curvature_across_per_m),
        ));
        self.bend_axes
            .push(state.bend.map_or([0.0; 3], |bend| bend.axis));
        self.eroded_thicknesses_m
            .push(nan_if_none(state.eroded_thickness_m));
        self.erosion_rates_m_per_my
            .push(nan_if_none(state.erosion_rate_m_per_my));
        Ok(())
    }

    /// The names the columns number their materials and forms by.
    pub fn names(&self) -> &Arc<NameTable> {
        &self.names
    }

    /// How many columns there are.
    pub fn len(&self) -> usize {
        self.starts.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many strata every column together holds.
    pub fn strata_len(&self) -> usize {
        self.materials.len()
    }

    pub fn column(&self, index: usize) -> Column<'_> {
        Column {
            columns: self,
            index,
            start: self.starts[index] as usize,
            end: self.starts[index + 1] as usize,
        }
    }

    /// Every column in order.
    pub fn iter(&self) -> impl Iterator<Item = Column<'_>> {
        (0..self.len()).map(|index| self.column(index))
    }

    /// Which traits the columns record.
    pub fn recorded_traits(&self) -> RecordedTraits {
        self.recorded_traits
    }

    /// Where each column's strata begin in the arrays below, and one more for where the last
    /// end.
    pub fn starts(&self) -> &[u32] {
        &self.starts
    }

    /// Each stratum's material, a number into [`Columns::names`], nought not known.
    pub fn materials(&self) -> &[u8] {
        &self.materials
    }

    /// Each stratum's form, a number into [`Columns::names`], nought not known.
    pub fn forms(&self) -> &[u8] {
        &self.forms
    }

    /// Each stratum's traits as stored, which [`Traits::from_byte`] reads.
    pub fn traits(&self) -> &[u8] {
        &self.traits
    }

    /// Each stratum's thickness in metres, not a number where not known.
    pub fn thicknesses_m(&self) -> &[f32] {
        &self.thicknesses_m
    }

    /// Each stratum's age in millions of years, not a number where not known.
    pub fn ages_my(&self) -> &[f32] {
        &self.ages_my
    }

    /// Each stratum's setting by number, which [`Setting::from_number`] reads.
    pub fn settings(&self) -> &[u8] {
        &self.settings
    }

    /// Each stratum's event by number, which [`Event::from_number`] reads.
    pub fn events(&self) -> &[u8] {
        &self.events
    }

    /// Each stratum's event's age in millions of years, not a number where not known.
    pub fn event_ages_my(&self) -> &[f32] {
        &self.event_ages_my
    }

    /// Each stratum's strain along its axis and across it ([`Strain`]), not a number where the
    /// strain is not known.
    pub fn log_shortenings_along(&self) -> &[f32] {
        &self.log_shortenings_along
    }

    pub fn log_shortenings_across(&self) -> &[f32] {
        &self.log_shortenings_across
    }

    /// Each stratum's strain's axis, meaning nothing where the strain is not known.
    pub fn strain_axes(&self) -> &[[f32; 3]] {
        &self.strain_axes
    }

    /// Each stratum's bed by number, nought for what is no bed.
    pub fn beds(&self) -> &[u32] {
        &self.beds
    }

    /// Each column's curvature along its bend's axis and across it ([`Bend`]), not a number
    /// where the bend is not known.
    pub fn curvatures_along_per_m(&self) -> &[f32] {
        &self.curvatures_along_per_m
    }

    pub fn curvatures_across_per_m(&self) -> &[f32] {
        &self.curvatures_across_per_m
    }

    /// Each column's bend's axis, meaning nothing where the bend is not known.
    pub fn bend_axes(&self) -> &[[f32; 3]] {
        &self.bend_axes
    }

    /// How much each column's top has been eroded, in metres, not a number where not known.
    pub fn eroded_thicknesses_m(&self) -> &[f32] {
        &self.eroded_thicknesses_m
    }

    /// How fast each column's top is being eroded, in metres a million years, not a number
    /// where not known.
    pub fn erosion_rates_m_per_my(&self) -> &[f32] {
        &self.erosion_rates_m_per_my
    }

    /// The bytes [`Columns::encode`] appends.
    pub(crate) fn encoded_len(&self, with_column_state: bool) -> usize {
        self.strata_len() * STRATUM_BYTES
            + if with_column_state {
                self.len() * COLUMN_STATE_BYTES
            } else {
                0
            }
    }

    /// How many strata each column has.
    pub(crate) fn strata_counts(&self) -> impl Iterator<Item = u8> {
        self.starts.windows(2).map(|pair| (pair[1] - pair[0]) as u8)
    }

    /// Appends every stratum's values as arrays side by side, then, where asked, every column's
    /// own state.
    pub(crate) fn encode(&self, into: &mut Vec<u8>, with_column_state: bool) {
        into.reserve(self.encoded_len(with_column_state));
        into.extend_from_slice(&self.materials);
        into.extend_from_slice(&self.forms);
        into.extend_from_slice(&self.traits);
        encode_floats(into, &self.thicknesses_m);
        encode_floats(into, &self.ages_my);
        into.extend_from_slice(&self.settings);
        into.extend_from_slice(&self.events);
        encode_floats(into, &self.event_ages_my);
        encode_floats(into, &self.log_shortenings_along);
        encode_floats(into, &self.log_shortenings_across);
        encode_axes(into, &self.strain_axes);
        into.extend(self.beds.iter().flat_map(|bed| bed.to_le_bytes()));
        if with_column_state {
            encode_floats(into, &self.curvatures_along_per_m);
            encode_floats(into, &self.curvatures_across_per_m);
            encode_axes(into, &self.bend_axes);
            encode_floats(into, &self.eroded_thicknesses_m);
            encode_floats(into, &self.erosion_rates_m_per_my);
        }
    }

    /// The columns these counts and the bytes [`Columns::encode`] wrote hold, refusing a stratum
    /// numbered past the names and bytes cut short. Columns stored without their own state have
    /// none known.
    pub(crate) fn decode(
        names: Arc<NameTable>,
        recorded_traits: RecordedTraits,
        strata_counts: &[u8],
        with_column_state: bool,
        from: &mut ByteReader<'_>,
    ) -> io::Result<Columns> {
        let mut starts = Vec::with_capacity(strata_counts.len() + 1);
        let mut end = 0u32;
        starts.push(end);
        for &count in strata_counts {
            end = end
                .checked_add(u32::from(count))
                .ok_or_else(|| malformed("more strata than columns held together count"))?;
            starts.push(end);
        }
        let (strata, columns) = (end as usize, strata_counts.len());
        let materials = from.bytes(strata)?.to_vec();
        let forms = from.bytes(strata)?.to_vec();
        let stored_bits = recorded_traits.stored_bits();
        let traits = from
            .bytes(strata)?
            .iter()
            .map(|byte| byte & stored_bits)
            .collect();
        let thicknesses_m = decode_floats(from, strata)?;
        let ages_my = decode_floats(from, strata)?;
        let settings = from.bytes(strata)?.to_vec();
        let events = from.bytes(strata)?.to_vec();
        let event_ages_my = decode_floats(from, strata)?;
        let log_shortenings_along = decode_floats(from, strata)?;
        let log_shortenings_across = decode_floats(from, strata)?;
        let strain_axes = decode_axes(from, strata)?;
        let beds_len = strata
            .checked_mul(size_of::<u32>())
            .ok_or_else(|| malformed("cut short"))?;
        let beds = decode_numbers(from.bytes(beds_len)?, u32::from_le_bytes);
        let state = |from: &mut ByteReader<'_>| {
            if with_column_state {
                decode_floats(from, columns)
            } else {
                Ok(vec![f32::NAN; columns])
            }
        };
        let curvatures_along_per_m = state(from)?;
        let curvatures_across_per_m = state(from)?;
        let bend_axes = if with_column_state {
            decode_axes(from, columns)?
        } else {
            vec![[0.0; 3]; columns]
        };
        let eroded_thicknesses_m = state(from)?;
        let erosion_rates_m_per_my = state(from)?;
        let numbered_past = |numbers: &[u8], names: &[String]| {
            numbers
                .iter()
                .any(|&number| usize::from(number) > names.len())
        };
        if numbered_past(&materials, names.materials()) || numbered_past(&forms, names.forms()) {
            return Err(malformed(
                "a stratum is numbered past the names its planet lists",
            ));
        }
        Ok(Columns {
            recorded_traits,
            names,
            starts,
            materials,
            forms,
            traits,
            thicknesses_m,
            ages_my,
            settings,
            events,
            event_ages_my,
            log_shortenings_along,
            log_shortenings_across,
            strain_axes,
            beds,
            curvatures_along_per_m,
            curvatures_across_per_m,
            bend_axes,
            eroded_thicknesses_m,
            erosion_rates_m_per_my,
        })
    }
}

/// Columns are the same where they say the same of every column by name, whatever numbers
/// each gave its names.
impl PartialEq for Columns {
    fn eq(&self, other: &Self) -> bool {
        let same_column = |(one, other): (Column<'_>, Column<'_>)| {
            one.state() == other.state()
                && one.len() == other.len()
                && (0..one.len()).all(|index| {
                    one.stratum(index) == other.stratum(index)
                        && one.material_name(index) == other.material_name(index)
                        && one.form_name(index) == other.form_name(index)
                })
        };
        self.recorded_traits == other.recorded_traits
            && self.len() == other.len()
            && self.iter().zip(other.iter()).all(same_column)
    }
}

/// One column.
#[derive(Clone, Copy)]
pub struct Column<'a> {
    columns: &'a Columns,
    index: usize,
    start: usize,
    end: usize,
}

impl<'a> Column<'a> {
    /// How many strata the column has.
    pub fn len(&self) -> usize {
        self.end - self.start
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Where the column's strata lie among its columns' arrays.
    pub fn strata_range(&self) -> Range<usize> {
        self.start..self.end
    }

    pub fn state(&self) -> ColumnState {
        let columns = self.columns;
        let bend =
            none_if_nan(columns.curvatures_along_per_m[self.index]).map(|curvature_along_per_m| {
                Bend {
                    curvature_along_per_m,
                    curvature_across_per_m: columns.curvatures_across_per_m[self.index],
                    axis: columns.bend_axes[self.index],
                }
            });
        ColumnState {
            bend,
            eroded_thickness_m: none_if_nan(columns.eroded_thicknesses_m[self.index]),
            erosion_rate_m_per_my: none_if_nan(columns.erosion_rates_m_per_my[self.index]),
        }
    }

    /// The stratum this many down from the top, the top being nought. A material or a form the
    /// planet names and this crate does not know is none here and is told by its name.
    pub fn stratum(&self, index_from_top: usize) -> Stratum {
        let columns = self.columns;
        let index = self.stratum_index(index_from_top);
        let strain =
            none_if_nan(columns.log_shortenings_along[index]).map(|log_shortening_along| Strain {
                log_shortening_along,
                log_shortening_across: columns.log_shortenings_across[index],
                axis: columns.strain_axes[index],
            });
        Stratum {
            material: self
                .material_name(index_from_top)
                .and_then(Material::from_name),
            form: self.form_name(index_from_top).and_then(Form::from_name),
            traits: Traits::from_byte(columns.traits[index]),
            thickness_m: none_if_nan(columns.thicknesses_m[index]),
            age_my: none_if_nan(columns.ages_my[index]),
            setting: Setting::from_number(columns.settings[index]),
            event: Event::from_number(columns.events[index]),
            event_age_my: none_if_nan(columns.event_ages_my[index]),
            strain,
            bed: NonZeroU32::new(columns.beds[index]),
        }
    }

    /// The strata from the top down.
    pub fn strata(&self) -> impl Iterator<Item = Stratum> + 'a {
        let column = *self;
        (0..column.len()).map(move |index_from_top| column.stratum(index_from_top))
    }

    /// What the planet names the material of a stratum, none where it is not known.
    pub fn material_name(&self, index_from_top: usize) -> Option<&'a str> {
        let index = self.stratum_index(index_from_top);
        self.columns
            .names
            .material_name(self.columns.materials[index])
    }

    /// What the planet names the form of a stratum, none where it is not known.
    pub fn form_name(&self, index_from_top: usize) -> Option<&'a str> {
        let index = self.stratum_index(index_from_top);
        self.columns.names.form_name(self.columns.forms[index])
    }

    /// Where a stratum of the column lies among its columns' arrays.
    fn stratum_index(&self, index_from_top: usize) -> usize {
        assert!(
            index_from_top < self.len(),
            "a column has no stratum {index_from_top}"
        );
        self.start + index_from_top
    }

    /// How many of the column's strata from its top are ice or snow, before any ground.
    pub fn ice_strata_count(&self) -> usize {
        let columns = self.columns;
        columns.forms[self.start..self.end]
            .iter()
            .take_while(|&&form| columns.names.is_ice_form(form))
            .count()
    }

    /// How deep ice and snow lie on top of the column's solid ground, nought where its top is
    /// ground. Ice whose thickness is not known adds nothing.
    pub fn ice_depth_m(&self) -> f32 {
        let ice = self.start..self.start + self.ice_strata_count();
        self.columns.thicknesses_m[ice]
            .iter()
            .filter(|thickness_m| !thickness_m.is_nan())
            .sum()
    }

    /// [`ice_depth_m`](Self::ice_depth_m) to the nearest whole metre a `u16` holds, as a
    /// block's surface stores it. A column's stored top is its solid ground plus this, so
    /// that the top less this is the solid ground again.
    pub fn whole_ice_depth_m(&self) -> u16 {
        self.ice_depth_m().round().clamp(0.0, f32::from(u16::MAX)) as u16
    }

    /// The columns this is one of.
    pub(crate) fn owner(&self) -> &'a Columns {
        self.columns
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::planet::tests::assert_refused;

    pub(crate) fn recorded_traits() -> RecordedTraits {
        RecordedTraits {
            stony: true,
            carbon: true,
            rust: false,
        }
    }

    /// An ice sheet as thick as the thickest of Antarctica's are, near enough.
    pub(crate) fn ice_sheet() -> Stratum {
        Stratum {
            material: Some(Material::ICE),
            form: Some(Form::Ice),
            thickness_m: Some(3_800.0),
            ..Stratum::default()
        }
    }

    pub(crate) fn soil() -> Stratum {
        Stratum {
            material: Some(Material::BASALT),
            form: Some(Form::Loam),
            traits: Traits {
                stony: 1,
                carbon: 3,
                rust: 0,
                spare: 0,
            },
            thickness_m: Some(0.02),
            age_my: Some(0.01),
            setting: Some(Setting::Land),
            event: Some(Event::Nothing),
            ..Stratum::default()
        }
    }

    pub(crate) fn folded_limestone() -> Stratum {
        Stratum {
            material: Some(Material::LIMESTONE),
            form: Some(Form::Solid),
            thickness_m: Some(412.5),
            age_my: Some(310.0),
            setting: Some(Setting::ShallowSea),
            event: Some(Event::Folded),
            event_age_my: Some(280.0),
            strain: Some(Strain {
                log_shortening_along: 0.4,
                log_shortening_across: -0.1,
                axis: [0.0, 0.6, 0.8],
            }),
            bed: NonZeroU32::new(70_003),
            ..Stratum::default()
        }
    }

    pub(crate) fn basement() -> Stratum {
        Stratum {
            material: Some(Material::GNEISS),
            form: Some(Form::Solid),
            ..Stratum::default()
        }
    }

    pub(crate) fn bent() -> ColumnState {
        ColumnState {
            bend: Some(Bend {
                curvature_along_per_m: -2.0e-7,
                curvature_across_per_m: 1.0e-8,
                axis: [1.0, 0.0, 0.0],
            }),
            eroded_thickness_m: Some(1_200.0),
            erosion_rate_m_per_my: Some(35.0),
        }
    }

    fn names() -> Arc<NameTable> {
        Arc::new(NameTable::known())
    }

    const COLUMN_COUNT: usize = 24;

    /// Columns of unlike lengths: none, one, several and the most a column holds, by turns.
    fn columns_of_unlike_lengths() -> Columns {
        let mut columns = Columns::new(names(), recorded_traits());
        let most: Vec<Stratum> = (0..MAX_STRATA)
            .map(|index| Stratum {
                thickness_m: Some((index + 1) as f32),
                ..folded_limestone()
            })
            .collect();
        for index in 0..COLUMN_COUNT {
            match index % 4 {
                0 => columns.push(ColumnState::default(), &[]).unwrap(),
                1 => columns.push(bent(), &[basement()]).unwrap(),
                2 => columns
                    .push(
                        ColumnState::default(),
                        &[ice_sheet(), soil(), folded_limestone(), basement()],
                    )
                    .unwrap(),
                _ => columns.push(bent(), &most).unwrap(),
            }
        }
        columns
    }

    fn encode_then_decode(columns: &Columns, with_column_state: bool) -> io::Result<Columns> {
        let mut bytes = Vec::new();
        columns.encode(&mut bytes, with_column_state);
        assert_eq!(bytes.len(), columns.encoded_len(with_column_state));
        let mut rest = ByteReader(&bytes);
        let strata_counts: Vec<u8> = columns.strata_counts().collect();
        let decoded = Columns::decode(
            Arc::clone(columns.names()),
            columns.recorded_traits,
            &strata_counts,
            with_column_state,
            &mut rest,
        )?;
        assert!(rest.is_empty());
        Ok(decoded)
    }

    #[test]
    fn columns_of_unlike_lengths_decode_the_same_as_encoded() {
        let columns = columns_of_unlike_lengths();
        let decoded = encode_then_decode(&columns, true).unwrap();
        assert_eq!(decoded, columns);
        assert_eq!(decoded.column(0).len(), 0);
        assert_eq!(decoded.column(3).len(), MAX_STRATA);
        assert_eq!(
            decoded.column(2).strata().collect::<Vec<_>>(),
            [ice_sheet(), soil(), folded_limestone(), basement()]
        );
        assert_eq!(decoded.column(1).state(), bent());
    }

    #[test]
    fn columns_encoded_without_their_state_keep_their_strata_and_know_no_state() {
        let columns = columns_of_unlike_lengths();
        let decoded = encode_then_decode(&columns, false).unwrap();
        assert_eq!(
            decoded.column(2).strata().collect::<Vec<_>>(),
            [ice_sheet(), soil(), folded_limestone(), basement()]
        );
        assert_eq!(decoded.column(1).state(), ColumnState::default());
    }

    #[test]
    fn a_column_is_read_by_where_it_starts_whatever_lies_before_it() {
        let columns = columns_of_unlike_lengths();
        assert_eq!(columns.column(22).stratum(2), folded_limestone());
        assert_eq!(columns.column(21).stratum(0), basement());
        assert_eq!(
            columns.strata_len(),
            COLUMN_COUNT / 4 * (1 + 4 + MAX_STRATA)
        );
    }

    #[test]
    fn cleared_columns_hold_none_and_take_new_ones() {
        let mut columns = columns_of_unlike_lengths();
        columns.clear();
        assert_eq!((columns.len(), columns.strata_len()), (0, 0));
        columns.push(bent(), &[soil()]).unwrap();
        assert_eq!(columns.column(0).strata().collect::<Vec<_>>(), [soil()]);
        assert_eq!(columns.column(0).state(), bent());
    }

    #[test]
    fn what_is_not_known_reads_as_none() {
        let mut columns = Columns::new(names(), RecordedTraits::default());
        columns
            .push(ColumnState::default(), &[Stratum::default()])
            .unwrap();
        let decoded = encode_then_decode(&columns, true).unwrap();
        assert_eq!(decoded.column(0).stratum(0), Stratum::default());
        assert_eq!(decoded.column(0).state(), ColumnState::default());
        assert_eq!(decoded.column(0).material_name(0), None);
    }

    /// One stratum's bytes as a file stores them, of a material, a form and a traits byte and
    /// nothing else known.
    fn stratum_bytes(material: u8, form: u8, traits: u8) -> Vec<u8> {
        let mut bytes = vec![material, form, traits];
        encode_floats(&mut bytes, &[f32::NAN; 2]);
        bytes.extend([0, 0]);
        encode_floats(&mut bytes, &[f32::NAN; 6]);
        bytes.extend([0; size_of::<u32>()]);
        assert_eq!(bytes.len(), STRATUM_BYTES);
        bytes
    }

    #[test]
    fn a_material_the_reader_does_not_know_reads_as_none_and_keeps_its_name() {
        let ours = NameTable::known();
        let theirs = Arc::new(
            NameTable::new(vec!["unobtainium".to_owned()], ours.forms().to_vec()).unwrap(),
        );
        let solid = theirs
            .forms()
            .iter()
            .position(|form| form == "solid")
            .unwrap() as u8
            + 1;
        let bytes = stratum_bytes(1, solid, 0);
        let decoded = Columns::decode(
            theirs,
            RecordedTraits::default(),
            &[1],
            false,
            &mut ByteReader(&bytes),
        )
        .unwrap();
        assert_eq!(decoded.column(0).stratum(0).material, None);
        assert_eq!(decoded.column(0).material_name(0), Some("unobtainium"));
        assert_eq!(decoded.column(0).stratum(0).form, Some(Form::Solid));
    }

    #[test]
    fn a_material_the_names_do_not_list_is_not_pushed() {
        let few =
            Arc::new(NameTable::new(vec!["granite".to_owned()], vec!["solid".to_owned()]).unwrap());
        let mut columns = Columns::new(few, RecordedTraits::default());
        assert_refused(columns.push(ColumnState::default(), &[basement()]));
        assert_eq!(
            columns.strata_len(),
            0,
            "a refused column leaves nothing behind"
        );
        let granite = Stratum {
            material: Some(Material::GRANITE),
            form: Some(Form::Solid),
            ..Stratum::default()
        };
        columns.push(ColumnState::default(), &[granite]).unwrap();
        assert_eq!(columns.column(0).stratum(0), granite);
    }

    #[test]
    fn a_trait_holds_nought_to_its_most_and_no_more() {
        let over = Traits {
            stony: 9,
            carbon: 2,
            rust: 3,
            spare: 1,
        };
        assert_eq!(
            Traits::from_byte(over.to_byte()),
            Traits {
                stony: Traits::MAX,
                carbon: 2,
                rust: 3,
                spare: 1
            }
        );
    }

    #[test]
    fn a_trait_not_recorded_reads_nought_whether_pushed_or_in_the_files_bytes() {
        let rusted = Traits {
            stony: 1,
            carbon: 3,
            rust: 2,
            spare: 1,
        };
        let without_rust = Traits { rust: 0, ..rusted };
        let mut columns = Columns::new(names(), recorded_traits());
        columns
            .push(
                ColumnState::default(),
                &[Stratum {
                    traits: rusted,
                    ..Stratum::default()
                }],
            )
            .unwrap();
        assert_eq!(columns.column(0).stratum(0).traits, without_rust);

        let bytes = stratum_bytes(0, 0, rusted.to_byte());
        let decoded = Columns::decode(
            names(),
            recorded_traits(),
            &[1],
            false,
            &mut ByteReader(&bytes),
        )
        .unwrap();
        assert_eq!(decoded.column(0).stratum(0).traits, without_rust);
        assert_eq!(Traits::from_byte(decoded.traits()[0]), without_rust);
        let all_recorded = RecordedTraits {
            rust: true,
            ..recorded_traits()
        };
        let decoded =
            Columns::decode(names(), all_recorded, &[1], false, &mut ByteReader(&bytes)).unwrap();
        assert_eq!(decoded.column(0).stratum(0).traits, rusted);
    }

    #[test]
    fn the_recorded_traits_decode_as_encoded() {
        for byte in 0..8 {
            assert_eq!(RecordedTraits::from_byte(byte).to_byte(), byte);
        }
        assert_eq!(
            RecordedTraits::from_byte(recorded_traits().to_byte()),
            recorded_traits()
        );
    }

    #[test]
    fn ice_on_top_is_told_from_the_ground_under_it() {
        let columns = columns_of_unlike_lengths();
        let under_ice = columns.column(2);
        assert_eq!(under_ice.ice_depth_m(), 3_800.0);
        assert_eq!(under_ice.ice_strata_count(), 1);
        assert_eq!(columns.column(1).ice_depth_m(), 0.0);
        assert_eq!(columns.column(1).ice_strata_count(), 0);
    }

    #[test]
    fn a_stratum_of_thickness_nought_or_under_is_refused() {
        let mut columns = Columns::new(names(), RecordedTraits::default());
        for thickness_m in [-1.0, 0.0, -0.0] {
            let of_no_thickness = Stratum {
                thickness_m: Some(thickness_m),
                ..basement()
            };
            assert_refused(columns.push(ColumnState::default(), &[soil(), of_no_thickness]));
            assert_eq!((columns.len(), columns.strata_len()), (0, 0));
        }
        let thinnest = Stratum {
            thickness_m: Some(f32::MIN_POSITIVE),
            ..basement()
        };
        columns.push(ColumnState::default(), &[thinnest]).unwrap();
    }

    #[test]
    fn air_is_taken_between_two_strata_and_refused_first_last_or_of_no_known_thickness() {
        let air = Stratum {
            material: Some(Material::AIR),
            form: Some(Form::Gas),
            thickness_m: Some(8.0),
            ..Stratum::default()
        };
        let of_no_known_thickness = Stratum {
            thickness_m: None,
            ..air
        };
        let mut columns = Columns::new(Arc::new(NameTable::known()), RecordedTraits::default());
        let state = ColumnState::default();
        assert_refused(columns.push(state, &[air, basement()]));
        assert_refused(columns.push(state, &[folded_limestone(), air]));
        assert_refused(columns.push(
            state,
            &[folded_limestone(), of_no_known_thickness, basement()],
        ));
        assert_eq!((columns.len(), columns.strata_len()), (0, 0));

        columns
            .push(state, &[folded_limestone(), air, basement()])
            .unwrap();
        let column = columns.column(0);
        assert_eq!(column.stratum(1), air);
        assert!(columns.names().is_gas_form(columns.forms()[1]));
        assert!(!columns.names().is_gas_form(columns.forms()[0]));
    }

    #[test]
    fn names_that_are_empty_listed_twice_or_too_many_are_refused() {
        let names = |names: &[&str]| {
            names
                .iter()
                .map(|name| name.to_string())
                .collect::<Vec<_>>()
        };
        let forms = || names(&["solid"]);
        NameTable::new(names(&["granite", "gneiss"]), forms()).unwrap();
        assert_refused(NameTable::new(names(&["granite", "granite"]), forms()));
        assert_refused(NameTable::new(
            names(&["granite"]),
            names(&["solid", "solid"]),
        ));
        assert_refused(NameTable::new(names(&["granite", ""]), forms()));
        let numbered = |count: usize| (0..count).map(|number| number.to_string()).collect();
        NameTable::new(numbered(usize::from(u8::MAX)), forms()).unwrap();
        assert_refused(NameTable::new(numbered(usize::from(u8::MAX) + 1), forms()));
    }

    #[test]
    fn a_name_is_asked_only_of_a_stratum_the_column_has() {
        let columns = columns_of_unlike_lengths();
        let one_stratum = columns.column(1);
        assert_eq!(one_stratum.material_name(0), Some("gneiss"));
        let past_the_last = std::panic::catch_unwind(|| one_stratum.material_name(1));
        assert!(
            past_the_last.is_err(),
            "the next column's name was handed back"
        );
    }

    #[test]
    fn more_strata_than_a_column_holds_are_refused() {
        let mut columns = Columns::new(names(), RecordedTraits::default());
        assert_refused(columns.push(ColumnState::default(), &vec![basement(); MAX_STRATA + 1]));
    }

    #[test]
    fn bytes_cut_short_and_a_stratum_numbered_past_its_names_are_refused() {
        let columns = columns_of_unlike_lengths();
        let mut bytes = Vec::new();
        columns.encode(&mut bytes, true);
        let strata_counts: Vec<u8> = columns.strata_counts().collect();
        let decode = |bytes: &[u8]| {
            Columns::decode(
                names(),
                recorded_traits(),
                &strata_counts,
                true,
                &mut ByteReader(bytes),
            )
        };
        assert_eq!(decode(&bytes).unwrap(), columns);
        assert_refused(decode(&bytes[..bytes.len() - 1]));
        let mut unnamed = bytes;
        unnamed[0] = u8::MAX;
        assert_refused(decode(&unnamed));
    }
}
