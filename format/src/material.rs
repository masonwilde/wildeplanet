//! What a stratum is made of, the form it is in, where it formed and what has happened to it:
//! the lists a column's strata are named from.
//!
//! A file names every material and form it uses, so these lists can grow and change order
//! without breaking a file already written. A setting and an event are stored by their numbers
//! here, from 1, with nought for not known, so new settings and events are only appended.

/// The kind of rock or ice a material is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MaterialFamily {
    /// Cooled under the ground, deep or shallow: a dyke's or a sill's rock is here too.
    Plutonic,
    /// Erupted at the surface.
    Volcanic,
    /// Made of broken or weathered rock, whatever broke it: a sediment's grains, the residue
    /// weathering leaves in place, or what an impact shattered.
    Clastic,
    /// Settled out of water or grown by living things.
    ChemicalOrOrganic,
    Metamorphic,
    /// Frozen water lying on the ground: a glacier, an ice sheet, a lasting snowfield. Liquid
    /// water is no stratum: rivers and lakes are the `water` section's, the sea the sea cells'.
    Ice,
    /// Air: a stratum empty of rock and ice.
    Gas,
}

struct MaterialInfo {
    name: &'static str,
    family: MaterialFamily,
}

/// What a stratum is made of: a rock, or ice. A file numbers its materials in a byte, so
/// the list holds 255 at most.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Material(u16);

macro_rules! materials {
    ($($constant:ident = $name:literal, $family:ident;)*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
        #[repr(u16)]
        enum Index { $($constant),* }

        const MATERIALS: &[MaterialInfo] = &[$(MaterialInfo { name: $name, family: MaterialFamily::$family }),*];

        impl Material {
            $(pub const $constant: Material = Material(Index::$constant as u16);)*

            /// Every material, in this crate's own order.
            pub const ALL: &[Material] = &[$(Material::$constant),*];
        }
    };
}

include!("material_list.rs");

impl Material {
    /// The material a file names so, none for a name this crate does not know.
    pub fn from_name(name: &str) -> Option<Material> {
        MATERIALS
            .iter()
            .position(|info| info.name == name)
            .map(|index| Material(index as u16))
    }

    /// The name a file stores the material by.
    pub fn name(self) -> &'static str {
        self.info().name
    }

    pub fn family(self) -> MaterialFamily {
        self.info().family
    }

    /// Where the material stands in [`Material::ALL`].
    pub(crate) fn index(self) -> usize {
        usize::from(self.0)
    }

    fn info(self) -> &'static MaterialInfo {
        &MATERIALS[usize::from(self.0)]
    }
}

impl std::fmt::Debug for Material {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// A list of named members in order. A file stores a member by name, or by its number here
/// where the list is also given to [`stored_by_number`].
macro_rules! named_list {
    ($(#[$doc:meta])* $list:ident { $($(#[$member_doc:meta])* $member:ident = $name:literal),* $(,)? }) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum $list { $($(#[$member_doc])* $member),* }

        impl $list {
            /// Every member, in this crate's own order.
            pub const ALL: &[$list] = &[$($list::$member),*];

            pub fn name(self) -> &'static str {
                match self { $($list::$member => $name),* }
            }

            pub fn from_name(name: &str) -> Option<$list> {
                Self::ALL.iter().copied().find(|member| member.name() == name)
            }
        }
    };
}

pub(crate) use named_list;

/// The numbers of a list a file stores by number and not by name, so the list only ever grows
/// at its end.
macro_rules! stored_by_number {
    ($list:ident) => {
        impl $list {
            /// The number a file stores the member by, from 1.
            pub fn number(self) -> u8 {
                self as u8 + 1
            }

            /// The member a file's number names, none for nought and for a number past the last.
            pub fn from_number(number: u8) -> Option<$list> {
                Self::ALL.get(usize::from(number).checked_sub(1)?).copied()
            }
        }
    };
}

named_list! {
    /// The form a stratum's material is in.
    Form {
        Solid = "solid",
        Boulders = "boulders",
        Gravel = "gravel",
        Sand = "sand",
        Silt = "silt",
        Clay = "clay",
        /// Every size together, as a glacier leaves it.
        MixedSizes = "mixed sizes",
        SoilSand = "soil sand",
        LoamySand = "loamy sand",
        SandyLoam = "sandy loam",
        Loam = "loam",
        SiltLoam = "silt loam",
        SoilSilt = "soil silt",
        SandyClayLoam = "sandy clay loam",
        ClayLoam = "clay loam",
        SiltyClayLoam = "silty clay loam",
        SandyClay = "sandy clay",
        SiltyClay = "silty clay",
        SoilClay = "soil clay",
        Ice = "ice",
        Snow = "snow",
        /// Empty of rock and ice: an opening between the stratum over it and the one under.
        Gas = "gas",
    }
}

impl Form {
    /// Where the form stands in [`Form::ALL`]. A file numbers its forms by its own list of
    /// names and not by this.
    pub(crate) fn index(self) -> usize {
        self as usize
    }

    /// Whether the form is one of soil's twelve textures.
    pub fn is_soil(self) -> bool {
        (Form::SoilSand.index()..=Form::SoilClay.index()).contains(&self.index())
    }

    /// Whether the form is loose ground that is no soil.
    pub fn is_loose(self) -> bool {
        (Form::Boulders.index()..=Form::MixedSizes.index()).contains(&self.index())
    }

    /// Whether the form is frozen water's, ice or snow.
    pub fn is_ice(self) -> bool {
        matches!(self, Form::Ice | Form::Snow)
    }

    /// Whether a stratum of the form is air: empty space inside a column, known to be empty.
    pub fn is_gas(self) -> bool {
        self == Form::Gas
    }
}

named_list! {
    /// Where a stratum formed.
    Setting {
        Ridge = "ridge",
        Craton = "craton",
        Arc = "arc",
        Rift = "rift",
        ShallowSea = "shallow sea",
        Shelf = "shelf",
        DeepSea = "deep sea",
        Land = "land",
        /// Scraped off a sinking floor and piled against the coast it sank under.
        Wedge = "wedge",
    }
}

stored_by_number!(Setting);

named_list! {
    /// What has happened to a stratum since it was laid, the last such thing.
    Event {
        Nothing = "nothing",
        Folded = "folded",
        Sheared = "sheared",
        Stretched = "stretched",
        /// On the seam where two plates welded into one.
        Sutured = "sutured",
        /// Slid under the other plate at a collision.
        Underthrust = "underthrust",
    }
}

stored_by_number!(Event);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_material_is_found_by_its_own_name_and_no_two_share_one() {
        for &material in Material::ALL {
            assert_eq!(Material::from_name(material.name()), Some(material));
        }
        let names: std::collections::BTreeSet<&str> = Material::ALL
            .iter()
            .map(|material| material.name())
            .collect();
        assert_eq!(
            names.len(),
            Material::ALL.len(),
            "two materials share a name"
        );
        assert_eq!(Material::from_name("unobtainium"), None);
        assert_eq!(Material::GRANITE.name(), "granite");
        assert_eq!(Material::ICE.family(), MaterialFamily::Ice);
        assert_eq!(Material::from_name("salt water"), None);
        assert_eq!(Material::from_name("fresh water"), None);
        assert_eq!(Form::from_name("liquid"), None);
    }

    #[test]
    fn common_rock_names_are_known() {
        let common = [
            "granite",
            "granodiorite",
            "diorite",
            "gabbro",
            "syenite",
            "anorthosite",
            "peridotite",
            "rhyolite",
            "dacite",
            "andesite",
            "basalt",
            "obsidian",
            "tuff",
            "scoria",
            "conglomerate",
            "breccia",
            "sandstone",
            "greywacke",
            "siltstone",
            "mudstone",
            "shale",
            "limestone",
            "dolostone",
            "chalk",
            "chert",
            "rock salt",
            "gypsum",
            "phosphorite",
            "peat",
            "lignite",
            "coal",
            "anthracite",
            "slate",
            "phyllite",
            "schist",
            "gneiss",
            "migmatite",
            "marble",
            "quartzite",
            "amphibolite",
            "greenschist",
            "blueschist",
            "eclogite",
            "serpentinite",
            "hornfels",
            "ice",
        ];
        for name in common {
            assert!(Material::from_name(name).is_some(), "{name} is gone");
        }
    }

    #[test]
    fn every_member_of_a_list_is_found_by_its_name_and_its_number_and_nought_names_none() {
        for &form in Form::ALL {
            assert_eq!(Form::from_name(form.name()), Some(form));
            assert_eq!(Form::ALL[form.index()], form);
        }
        for &setting in Setting::ALL {
            assert_eq!(Setting::from_name(setting.name()), Some(setting));
            assert_eq!(Setting::from_number(setting.number()), Some(setting));
        }
        for &event in Event::ALL {
            assert_eq!(Event::from_number(event.number()), Some(event));
        }
        assert_eq!(Setting::from_number(0), None);
        assert_eq!(Setting::from_number(Setting::ALL.len() as u8 + 1), None);
        assert_eq!(Event::Nothing.number(), 1);
    }

    #[test]
    fn the_crates_materials_and_forms_fit_the_byte_a_file_numbers_them_in() {
        assert!(Material::ALL.len() <= usize::from(u8::MAX));
        assert!(Form::ALL.len() <= usize::from(u8::MAX));
    }

    #[test]
    fn a_form_is_of_one_family_and_only_solid_of_none() {
        for &form in Form::ALL {
            let families = [
                form.is_soil(),
                form.is_loose(),
                form.is_ice(),
                form.is_gas(),
            ]
            .into_iter()
            .filter(|&is| is)
            .count();
            assert_eq!(families, usize::from(form != Form::Solid), "{form:?}");
        }
        assert!(Form::Loam.is_soil() && Form::Gravel.is_loose() && Form::Snow.is_ice());
        assert!(Form::Gas.is_gas());
        assert_eq!(Form::ALL.iter().filter(|form| form.is_soil()).count(), 12);
    }
}
