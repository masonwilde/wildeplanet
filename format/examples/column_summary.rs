//! Prints what a planet's columns say of its ground, for reading by eye: how fast the land is
//! wearing and how much it has lost, which rock lies at the top of the land, how sharply the
//! plate is bent, and how far the deepest rock was strained. It holds the whole ground, so it
//! is for planets up to about 1,024 cells a face.

use std::collections::BTreeMap;
use std::fs::File;
use std::io;
use std::path::PathBuf;

use clap::Parser;
use wildeplanet_format::columns::Traits;
use wildeplanet_format::material::Event;
use wildeplanet_format::planet_ground::PlanetGround;

/// Prints what a planet's columns say of its wear, top rock, bend and strain.
#[derive(Parser)]
struct Args {
    /// The planet file to read.
    planet: PathBuf,
}

/// The least, the mean and the most of some values, none where there are no values.
fn least_mean_most(values: &[f64]) -> Option<(f64, f64, f64)> {
    let least = values.iter().copied().reduce(f64::min)?;
    let most = values.iter().copied().reduce(f64::max)?;
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    Some((least, mean, most))
}

fn print_range(what: &str, values: &[f64]) {
    match least_mean_most(values) {
        Some((least, mean, most)) => {
            println!("{what}: {least:.3e} least, {mean:.3e} mean, {most:.3e} most")
        }
        None => println!("{what}: not known anywhere"),
    }
}

fn percent(part: usize, whole: usize) -> f64 {
    100.0 * part as f64 / whole.max(1) as f64
}

fn main() -> io::Result<()> {
    let ground = PlanetGround::read(File::open(Args::parse().planet)?)?;
    let columns = ground.columns();
    let (mut rates, mut eroded, mut sharper_bends, mut strains) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut top_rock_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut event_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut top_form_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut soil_depths_m = Vec::new();
    let (mut land, mut rusted_soils, mut richest_soils) = (0, 0, 0);
    for (sample, column) in columns.iter().enumerate() {
        let state = column.state();
        sharper_bends.extend(state.bend.map(|bend| f64::from(bend.curvature_along_per_m)));
        if let Some(deepest) = column.strata().last() {
            strains.extend(deepest.strain.map(|strain| {
                f64::from(strain.log_shortening_along + strain.log_shortening_across)
            }));
            let event = deepest.event.map_or("not known", Event::name);
            *event_counts.entry(event.to_owned()).or_default() += 1;
        }
        if ground.is_sea(sample) {
            continue;
        }
        land += 1;
        rates.extend(state.erosion_rate_m_per_my.map(f64::from));
        eroded.extend(state.eroded_thickness_m.map(f64::from));
        let top_rock = (0..column.len())
            .find(|&index| column.form_name(index) == Some("solid"))
            .and_then(|index| column.material_name(index))
            .unwrap_or("none");
        *top_rock_counts.entry(top_rock.to_owned()).or_default() += 1;
        let top = column.stratum(0);
        let top_form = column.form_name(0).unwrap_or("not known");
        *top_form_counts.entry(top_form.to_owned()).or_default() += 1;
        if top
            .form
            .is_some_and(|form| form.is_soil() || form.is_loose())
        {
            soil_depths_m.extend(top.thickness_m.map(f64::from));
            rusted_soils += usize::from(top.traits.rust > 0);
            richest_soils += usize::from(top.traits.carbon == Traits::MAX);
        }
    }
    println!(
        "{} columns, {:.1} % land",
        columns.len(),
        percent(land, columns.len())
    );
    print_range("land wearing now, m a million years", &rates);
    print_range("land worn off, m", &eroded);
    for (rock, count) in &top_rock_counts {
        println!(
            "land with {rock} as its top rock: {:.1} %",
            percent(*count, land)
        );
    }
    for (form, count) in &top_form_counts {
        println!(
            "land with {form} at its top: {:.1} %",
            percent(*count, land)
        );
    }
    print_range("soil and loose ground on land, m deep", &soil_depths_m);
    println!(
        "soil and loose ground that is rusted: {:.1} %, richest in carbon: {:.1} %",
        percent(rusted_soils, soil_depths_m.len()),
        percent(richest_soils, soil_depths_m.len())
    );
    print_range("the plate's sharper bend, 1/m", &sharper_bends);
    print_range("the deepest rock's strain, log", &strains);
    for (event, count) in &event_counts {
        println!(
            "columns whose deepest rock's event is {event}: {:.1} %",
            percent(*count, columns.len())
        );
    }
    Ok(())
}
