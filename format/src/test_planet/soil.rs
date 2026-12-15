//! The soil on the test planet's land: how deep, of what, and how stony, rich and rusted.
//!
//! The depth is the one at which soil is made from rock as fast as the ground wears. Rock
//! turns to soil slower the deeper the soil over it, `ε(H) = ε0 e^(−k H)`, in Heimsath, Furbish
//! and Dietrich 2005, "The illusion of diffusion: Field evidence for depth-dependent sediment
//! transport", Geology 33 (12), equation 2, fitted at Point Reyes, California, on granitic rock
//! under a Mediterranean climate: `(88 ± 6) e^(−(0.017 ± 0.001) H)` metres a million years,
//! `H` the soil's depth in centimetres measured straight down. Set equal to how fast the
//! ground wears ([`super::wear`]) that gives `H = ln(ε0 / E) / k`. Where the ground wears
//! faster than bare rock turns to soil there is none and the rock is bare.
//!
//! The paper finds rock standing bare as tors wearing slower than rock under thin soil. That
//! is left out: here rock with no soil wears as fast as the slope says.
//!
//! What the soil is made of follows the rock under it, and how rich and rusted it is follows
//! what grows on it. Those two tables and the stoniness are this planet's own, from no paper.

use crate::biome::Biome;
use crate::columns::{Stratum, Traits};
use crate::material::{Event, Form, Material, MaterialFamily, Setting};
use crate::test_planet::strain::UNSTRAINED;
use crate::test_planet::{round_to_figures, round_to_step};

/// The paper's `ε0`, how fast rock under no soil turns to soil.
const BARE_ROCK_PRODUCTION_M_PER_MY: f64 = 88.0;

/// The paper's `k`, how fast the making of soil falls off with the soil's depth.
const PRODUCTION_DECLINE_PER_CM: f64 = 0.017;

/// The deepest soil the paper finds on its ridges, 115 cm. Ground wearing slower than makes
/// soil this deep has soil this deep: the fit runs off to no end as the wear goes to nought.
const MAX_FITTED_DEPTH_M: f64 = 1.15;

const CM_PER_M: f64 = 100.0;

/// The step a soil's depth is rounded to before it is stored, in metres.
const STORED_DEPTH_STEP_M: f64 = 0.01;

/// The figures a soil's age is rounded to before it is stored.
const STORED_AGE_FIGURES: i32 = 2;

/// How deep the soil is on ground wearing this fast, in metres: nought where the ground wears
/// as fast as bare rock turns to soil or faster.
pub(super) fn depth_m(erosion_rate_m_per_my: f64) -> f64 {
    if erosion_rate_m_per_my >= BARE_ROCK_PRODUCTION_M_PER_MY {
        return 0.0;
    }
    if erosion_rate_m_per_my <= 0.0 {
        return MAX_FITTED_DEPTH_M;
    }
    let depth_cm =
        (BARE_ROCK_PRODUCTION_M_PER_MY / erosion_rate_m_per_my).ln() / PRODUCTION_DECLINE_PER_CM;
    (depth_cm / CM_PER_M).min(MAX_FITTED_DEPTH_M)
}

/// The soil weathered from a rock, by the rock's family: sandy from the rocks made of quartz
/// sand, a sandy loam from rock cooled at depth, clayey from lavas and from rock laid by
/// water's chemistry or by life, silty from the other rocks of broken grains, and plain loam
/// from rock remade by heat and from a rock not known.
fn texture(rock: Option<Material>) -> Form {
    let is_quartz_sand = [Material::SANDSTONE, Material::QUARTZITE, Material::CHERT]
        .map(Some)
        .contains(&rock);
    if is_quartz_sand {
        return Form::LoamySand;
    }
    match rock.map(Material::family) {
        Some(MaterialFamily::Plutonic) => Form::SandyLoam,
        Some(MaterialFamily::Volcanic) => Form::SiltyClayLoam,
        Some(MaterialFamily::ChemicalOrOrganic) => Form::ClayLoam,
        Some(MaterialFamily::Clastic) => Form::SiltLoam,
        Some(MaterialFamily::Metamorphic | MaterialFamily::Water | MaterialFamily::Gas) | None => {
            Form::Loam
        }
    }
}

/// How rich in carbon and how rusted the soil under a biome is, each from nought to
/// [`Traits::MAX`]: richest where the cold or the wet keeps what dies from rotting, most
/// rusted where warm rain has long washed all but the iron out.
fn carbon_and_rust(biome: Biome) -> (u8, u8) {
    use Biome::*;
    match biome {
        BorealForests | Tundra | FloodedGrasslands | Mangroves => (3, 0),
        TemperateConiferForests | TemperateBroadleafMixedForests | TemperateGrasslands => (2, 0),
        MontaneGrasslands => (2, 0),
        TropicalMoistBroadleafForests => (2, 3),
        TropicalDryBroadleafForests | TropicalConiferousForests | TropicalGrasslands => (1, 2),
        MediterraneanForests => (1, 1),
        Deserts => (0, 1),
        RockAndIce => (0, 0),
    }
}

/// How stony soil is on ground wearing this fast: the nearer the wear comes to outrunning the
/// making of soil, the more of the soil is broken rock.
fn stoniness(erosion_rate_m_per_my: f64) -> u8 {
    let fraction_of_bare_rock = erosion_rate_m_per_my / BARE_ROCK_PRODUCTION_M_PER_MY;
    (fraction_of_bare_rock.clamp(0.0, 1.0) * f64::from(Traits::MAX)).round() as u8
}

/// The soil on land wearing this fast, of this rock, under this biome. None where the wear
/// leaves no soil and where nothing grows but on rock and ice. Under a desert the ground is
/// loose sand and no soil. The soil's age is how long the wear takes to carry its depth off.
pub(super) fn soil(
    rock: Option<Material>,
    biome: Biome,
    erosion_rate_m_per_my: f64,
) -> Option<Stratum> {
    let depth_m = round_to_step(depth_m(erosion_rate_m_per_my), STORED_DEPTH_STEP_M);
    if depth_m == 0.0 || biome == Biome::RockAndIce {
        return None;
    }
    let (carbon, rust) = carbon_and_rust(biome);
    let form = if biome == Biome::Deserts {
        Form::Sand
    } else {
        texture(rock)
    };
    let age_my = f64::from(depth_m) / erosion_rate_m_per_my;
    Some(Stratum {
        material: rock,
        form: Some(form),
        traits: Traits {
            stony: stoniness(erosion_rate_m_per_my),
            carbon,
            rust,
            spare: 0,
        },
        thickness_m: Some(depth_m),
        age_my: Some(round_to_figures(age_my, STORED_AGE_FIGURES)),
        setting: Some(Setting::Land),
        event: Some(Event::Nothing),
        strain: Some(UNSTRAINED),
        ..Stratum::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEVEL_GROUND_M_PER_MY: f64 = 50.0;

    fn forest_soil(erosion_rate_m_per_my: f64) -> Option<Stratum> {
        soil(
            Some(Material::GRANITE),
            Biome::TemperateBroadleafMixedForests,
            erosion_rate_m_per_my,
        )
    }

    #[test]
    fn soil_is_as_deep_as_halves_its_making_where_the_ground_wears_half_as_fast_as_bare_rock() {
        let depth_m = depth_m(BARE_ROCK_PRODUCTION_M_PER_MY / 2.0);
        assert!((0.35..0.45).contains(&depth_m), "{depth_m} m");
    }

    #[test]
    fn soil_is_thinner_the_faster_the_ground_wears_and_gone_where_wear_outruns_its_making() {
        let depths_m: Vec<f64> = [10.0, 30.0, 50.0, 70.0, 87.0].map(depth_m).to_vec();
        assert!(
            depths_m.windows(2).all(|pair| pair[0] > pair[1]),
            "{depths_m:?}"
        );
        assert!(depths_m.iter().all(|&depth_m| depth_m > 0.0));
        assert_eq!(depth_m(BARE_ROCK_PRODUCTION_M_PER_MY), 0.0);
        assert_eq!(forest_soil(120.0), None);
    }

    #[test]
    fn ground_that_hardly_wears_has_the_deepest_soil_the_paper_found_and_no_deeper() {
        assert_eq!(depth_m(0.0), MAX_FITTED_DEPTH_M);
        assert_eq!(depth_m(1e-6), MAX_FITTED_DEPTH_M);
    }

    #[test]
    fn a_soil_is_as_old_as_the_wear_takes_to_carry_it_off() {
        let soil = forest_soil(LEVEL_GROUND_M_PER_MY).unwrap();
        let carried_off_my = f64::from(soil.thickness_m.unwrap()) / LEVEL_GROUND_M_PER_MY;
        let age_my = f64::from(soil.age_my.unwrap());
        assert!((age_my / carried_off_my - 1.0).abs() < 0.01, "{age_my} My");
    }

    #[test]
    fn soil_is_stonier_the_faster_the_ground_wears() {
        let stony = |rate| forest_soil(rate).unwrap().traits.stony;
        assert!(stony(10.0) < stony(LEVEL_GROUND_M_PER_MY));
        assert!(stony(LEVEL_GROUND_M_PER_MY) <= stony(85.0));
        assert_eq!(stony(85.0), Traits::MAX);
    }

    #[test]
    fn a_soils_texture_follows_its_rock_and_a_deserts_ground_is_loose_sand() {
        let form_on = |rock, biome| soil(Some(rock), biome, LEVEL_GROUND_M_PER_MY).unwrap().form;
        let forest = Biome::BorealForests;
        let forms = [Material::SANDSTONE, Material::LIMESTONE, Material::GRANITE]
            .map(|rock| form_on(rock, forest).unwrap());
        assert!(forms.iter().all(|form| form.is_soil()));
        assert!(forms[0] != forms[1] && forms[1] != forms[2] && forms[0] != forms[2]);
        let desert = form_on(Material::LIMESTONE, Biome::Deserts).unwrap();
        assert!(desert.is_loose() && !desert.is_soil());
    }

    #[test]
    fn rust_is_under_the_tropics_and_most_carbon_under_the_cold_and_nothing_on_rock_and_ice() {
        let traits_under = |biome| {
            soil(Some(Material::GRANITE), biome, LEVEL_GROUND_M_PER_MY).map(|soil| soil.traits)
        };
        let rainforest = traits_under(Biome::TropicalMoistBroadleafForests).unwrap();
        let taiga = traits_under(Biome::BorealForests).unwrap();
        let desert = traits_under(Biome::Deserts).unwrap();
        assert!(rainforest.rust > taiga.rust && rainforest.rust > desert.rust);
        assert!(taiga.carbon > rainforest.carbon && rainforest.carbon > desert.carbon);
        assert_eq!(traits_under(Biome::RockAndIce), None);
    }
}
