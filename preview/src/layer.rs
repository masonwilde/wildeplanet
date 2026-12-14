//! One thing a globe is coloured by: a byte for every cell, and what the bytes mean.

/// The step of a cell whose value is not known.
pub const UNKNOWN_STEP: u8 = u8::MAX;

/// The highest step a known value takes, and so the most kinds a layer names.
pub const MAX_STEP: u8 = UNKNOWN_STEP - 1;

/// What a layer's steps stand for.
#[derive(Clone, Debug, PartialEq)]
pub enum Scale {
    /// Step nought is `least`, [`MAX_STEP`] is `most` and the steps between are evenly spaced.
    /// A signed measure's `least` is its `most` under nought, so nought is the middle step.
    Measure {
        unit: String,
        least: f64,
        most: f64,
        is_signed: bool,
    },
    /// A step is the place of its kind's name in this list.
    Kinds { names: Vec<String> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub name: String,
    pub scale: Scale,
    /// A step for every cell, in grid order.
    pub steps: Vec<u8>,
}

impl Layer {
    /// A layer of a measure, stepped between the least and the most of its known values. None
    /// where no cell's value is known.
    pub fn measure(
        name: &str,
        unit: &str,
        is_signed: bool,
        values: &[Option<f64>],
    ) -> Option<Layer> {
        let known = || values.iter().flatten().copied();
        let (least, most) = (known().reduce(f64::min)?, known().reduce(f64::max)?);
        let (least, most) = if is_signed {
            let reach = least.abs().max(most.abs());
            (-reach, reach)
        } else {
            (least, most)
        };
        Some(Layer {
            name: name.to_owned(),
            scale: Scale::Measure {
                unit: unit.to_owned(),
                least,
                most,
                is_signed,
            },
            steps: values
                .iter()
                .map(|value| value.map_or(UNKNOWN_STEP, |value| step_of(value, least, most)))
                .collect(),
        })
    }

    /// A layer of kinds, naming those some cell has in the order they are first met. None where
    /// no cell's kind is known. A kind met after [`MAX_STEP`] others have been named is drawn
    /// as not known.
    pub fn kinds(name: &str, kinds: &[Option<&str>]) -> Option<Layer> {
        let mut names: Vec<String> = Vec::new();
        let steps = kinds
            .iter()
            .map(|kind| {
                let Some(kind) = kind else {
                    return UNKNOWN_STEP;
                };
                let place = names.iter().position(|name| name == kind).or_else(|| {
                    (names.len() < usize::from(MAX_STEP)).then(|| {
                        names.push((*kind).to_owned());
                        names.len() - 1
                    })
                });
                place.map_or(UNKNOWN_STEP, |place| place as u8)
            })
            .collect();
        (!names.is_empty()).then(|| Layer {
            name: name.to_owned(),
            scale: Scale::Kinds { names },
            steps,
        })
    }
}

fn step_of(value: f64, least: f64, most: f64) -> u8 {
    if most <= least {
        return 0;
    }
    let fraction = ((value - least) / (most - least)).clamp(0.0, 1.0);
    (fraction * f64::from(MAX_STEP)).round() as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_measure_steps_from_its_least_to_its_most_in_order_and_keeps_not_known_apart() {
        let values = [Some(3.0), None, Some(-1.0), Some(1.0), Some(7.0)];
        let layer = Layer::measure("depth", "m", false, &values).unwrap();
        let Scale::Measure { least, most, .. } = layer.scale else {
            panic!("a measure has a measure's scale");
        };
        assert_eq!((least, most), (-1.0, 7.0));
        assert_eq!(layer.steps[2], 0);
        assert_eq!(layer.steps[4], MAX_STEP);
        assert_eq!(layer.steps[1], UNKNOWN_STEP);
        assert!(layer.steps[2] < layer.steps[3] && layer.steps[3] < layer.steps[0]);
    }

    #[test]
    fn a_signed_measure_puts_nought_on_its_middle_step() {
        let values = [Some(-2.0), Some(0.0), Some(6.0)];
        let layer = Layer::measure("bend", "1/m", true, &values).unwrap();
        assert_eq!(layer.steps[1], MAX_STEP / 2);
        assert_eq!(layer.steps[2], MAX_STEP);
        assert!(
            layer.steps[0] > 0,
            "the lesser reach does not touch the end"
        );
    }

    #[test]
    fn a_layer_known_nowhere_is_no_layer() {
        assert_eq!(Layer::measure("rate", "m/My", false, &[None, None]), None);
        assert_eq!(Layer::kinds("rock", &[None, None]), None);
    }

    #[test]
    fn kinds_are_named_once_each_and_a_step_is_its_names_place() {
        let kinds = [Some("granite"), None, Some("basalt"), Some("granite")];
        let layer = Layer::kinds("rock", &kinds).unwrap();
        let Scale::Kinds { names } = &layer.scale else {
            panic!("kinds have a kinds' scale");
        };
        assert_eq!(names, &["granite", "basalt"]);
        let named: Vec<Option<&str>> = layer
            .steps
            .iter()
            .map(|&step| names.get(usize::from(step)).map(String::as_str))
            .collect();
        assert_eq!(named, kinds);
    }
}
