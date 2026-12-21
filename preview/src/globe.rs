//! A planet as a globe page draws it: a grid no wider than the planet's own, each cell showing
//! the planet's column at its middle, so every value drawn is a real column's and none a blend.

use wildeplanet_format::columns::{Column, RecordedTraits, Stratum, Traits};
use wildeplanet_format::cube::{CubeGrid, Face};
use wildeplanet_format::drains_to;
use wildeplanet_format::field::Field;
use wildeplanet_format::landforms::{
    CLIFF, LandformLine, LandformPoint, Landforms, RIDGE, VALLEY_FLOOR,
};
use wildeplanet_format::planet_ground::{PlanetGround, SEA_LEVEL_M};
use wildeplanet_format::point_landforms::{PASS, PointLandforms, SUMMIT};
use wildeplanet_format::water::Water;

use crate::layer::Layer;

const SOLID_FORM: &str = "solid";

/// What a trait's amount is counted in.
const TRAIT_UNIT: &str = "nought to 3";

pub struct Globe {
    pub grid: CubeGrid,
    /// How high the solid ground stands at every cell corner, in [`corner_heights_m`]'s order.
    pub solid_corner_heights_m: Vec<i16>,
    /// The same for the top of each column, its ice's where it has ice and the sea's where the
    /// sea covers it.
    pub surface_corner_heights_m: Vec<i16>,
    /// One for a sea cell and nought for any other, in grid order.
    pub is_sea: Vec<u8>,
    pub layers: Vec<Layer>,
    /// The planet's water as lines to draw: [`WATERCOURSE_LINE_END_NUMBERS`] numbers
    /// for each end of each line, [`LINES_PER_SEGMENT`] lines along the curve between every
    /// two points that follow one another along a reach, then one line for each side of each
    /// body's outline.
    pub watercourse_line_ends: Vec<f32>,
    /// The planet's landforms as lines to draw, one list for each of [`DRAWN_LANDFORMS`] in
    /// order, their ends numbered as the watercourses' are, [`LINES_PER_SEGMENT`] lines along
    /// the curve between every two points of a line, each end at the height and with the flow
    /// its kind's [`DrawnLandform`] says.
    pub landform_line_ends: Vec<Vec<f32>>,
    /// The planet's point landforms as dots to draw, one list for each of
    /// [`DRAWN_POINT_LANDFORMS`] in order, each dot numbered as a line's end is, at its
    /// elevation and with its kind's [`DrawnPointLandform::flow`].
    pub point_landform_ends: Vec<Vec<f32>>,
}

/// The numbers a line's end takes: its direction, its height in metres and its flow in cubic
/// metres a second. The height is a reach's bed, a body's water or a landform's top or foot,
/// and the flow of a line of a body's outline is [`OUTLINE_FLOW`] and of a landform its kind's
/// [`DrawnLandform::flow`].
pub const WATERCOURSE_LINE_END_NUMBERS: usize = 5;

/// What the end of a line of a body's outline has for its flow, which no reach has, so the
/// page tells the two apart.
pub const OUTLINE_FLOW: f32 = -1.0;

/// A kind of landform the page draws.
pub struct DrawnLandform {
    pub kind: &'static str,
    /// What its lines' ends have for their flow, which no reach, outline or other kind has, so
    /// the page tells them apart.
    pub flow: f32,
    /// Whether its line is drawn at its top, or else at its foot.
    pub is_drawn_at_top: bool,
}

/// The kinds of landform the page draws, in the order it is given them. A cliff and a ridge
/// are drawn along their tops, a valley floor along its floor.
pub const DRAWN_LANDFORMS: [DrawnLandform; 3] = [
    DrawnLandform {
        kind: CLIFF,
        flow: -2.0,
        is_drawn_at_top: true,
    },
    DrawnLandform {
        kind: RIDGE,
        flow: -3.0,
        is_drawn_at_top: true,
    },
    DrawnLandform {
        kind: VALLEY_FLOOR,
        flow: -4.0,
        is_drawn_at_top: false,
    },
];

/// A kind of point landform the page draws, as a dot.
pub struct DrawnPointLandform {
    pub kind: &'static str,
    /// What its dots have for their flow, which no reach, outline, line or other kind has, so
    /// the page tells them apart.
    pub flow: f32,
}

/// The kinds of point landform the page draws, in the order it is given them.
pub const DRAWN_POINT_LANDFORMS: [DrawnPointLandform; 2] = [
    DrawnPointLandform {
        kind: SUMMIT,
        flow: -5.0,
    },
    DrawnPointLandform {
        kind: PASS,
        flow: -6.0,
    },
];

/// How many straight lines a reach's curve between two points is drawn as.
pub const LINES_PER_SEGMENT: u32 = 4;

impl Globe {
    /// The globe with the planet's water drawn on it, which must be water
    /// `Water::validate` takes.
    pub fn with_water(mut self, water: &Water) -> Globe {
        let curves = water.curves();
        let mut ends = Vec::new();
        for reach in 0..water.reaches.len() {
            for segment in 0..curves.segment_count(reach) {
                for line in 0..LINES_PER_SEGMENT {
                    for end in [line, line + 1] {
                        let share = f64::from(end) / f64::from(LINES_PER_SEGMENT);
                        let place = curves.place_at(reach, segment, share);
                        let [x, y, z] = place.direction.to_array();
                        ends.extend(
                            [x, y, z, place.bed_elevation_m, place.flow_m3_per_s]
                                .map(|number| number as f32),
                        );
                    }
                }
            }
        }
        for body in &water.bodies {
            let corners = body.outline.iter();
            for (from, to) in corners.clone().zip(corners.cycle().skip(1)) {
                for [x, y, z] in [from, to] {
                    ends.extend([*x, *y, *z, body.water_elevation_m, OUTLINE_FLOW]);
                }
            }
        }
        self.watercourse_line_ends = ends;
        self
    }

    /// The globe with the planet's landforms of the kinds in [`DRAWN_LANDFORMS`] drawn on it,
    /// which must be landforms `Landforms::validate` takes. Lines of other kinds are left out.
    pub fn with_landforms(mut self, landforms: &Landforms) -> Globe {
        self.landform_line_ends = DRAWN_LANDFORMS
            .iter()
            .map(|drawn| {
                let kind = landforms.kind_number(drawn.kind);
                let lines = landforms.lines.iter().filter(|line| Some(line.kind) == kind);
                lines.flat_map(|line| landform_line_ends(line, drawn)).collect()
            })
            .collect();
        self
    }

    /// The globe with the planet's point landforms of the kinds in [`DRAWN_POINT_LANDFORMS`]
    /// drawn on it. Points of other kinds are left out.
    pub fn with_point_landforms(mut self, points: &PointLandforms) -> Globe {
        self.point_landform_ends = DRAWN_POINT_LANDFORMS
            .iter()
            .map(|drawn| {
                let kind = points.kind_number(drawn.kind);
                let points = points.points.iter().filter(|point| Some(point.kind) == kind);
                points
                    .flat_map(|point| {
                        let [x, y, z] = point.direction;
                        [x, y, z, point.elevation_m, drawn.flow]
                    })
                    .collect()
            })
            .collect();
        self
    }

    /// A globe of a planet's ground and fields on a grid of `cells_per_side`, or of the
    /// ground's own width where that is less. A layer nothing in the planet knows is left out,
    /// and so is `drains_to`, whose numbers name reaches and bodies and measure nothing.
    pub fn new(ground: &PlanetGround, fields: &[Field], cells_per_side: u32) -> Globe {
        let grid = CubeGrid::new(cells_per_side.min(ground.grid().cells_per_side()));
        let samples = middle_samples(ground.grid(), grid);
        let columns: Vec<Column<'_>> = samples
            .iter()
            .map(|&sample| ground.columns().column(sample))
            .collect();
        let corner_heights_of = |height_m: &dyn Fn(usize) -> f32| {
            let cell_heights_m: Vec<f32> = samples.iter().map(|&sample| height_m(sample)).collect();
            corner_heights_m(grid, &cell_heights_m)
        };
        let mut layers = column_layers(&columns, ground.columns().recorded_traits());
        let measured = fields
            .iter()
            .filter(|field| field.description().name != drains_to::NAME);
        layers.extend(measured.filter_map(|field| field_layer(field, grid)));
        Globe {
            grid,
            solid_corner_heights_m: corner_heights_of(&|sample| ground.solid_elevation_m(sample)),
            surface_corner_heights_m: corner_heights_of(&|sample| {
                f32::from(surface_elevation_m(ground, sample))
            }),
            is_sea: samples
                .iter()
                .map(|&sample| u8::from(ground.is_sea(sample)))
                .collect(),
            layers,
            watercourse_line_ends: Vec::new(),
            landform_line_ends: DRAWN_LANDFORMS.iter().map(|_| Vec::new()).collect(),
            point_landform_ends: DRAWN_POINT_LANDFORMS.iter().map(|_| Vec::new()).collect(),
        }
    }
}

/// The ends of the lines a landform line is drawn as, at the height and with the flow its kind
/// is drawn with.
fn landform_line_ends(line: &LandformLine, drawn: &DrawnLandform) -> Vec<f32> {
    let height_m = |point: &LandformPoint| {
        if drawn.is_drawn_at_top {
            point.top_elevation_m
        } else {
            point.foot_elevation_m
        }
    };
    let curve = line.curve();
    let mut ends = Vec::new();
    for segment in 0..curve.segment_count() {
        let next = (segment + 1) % line.points.len();
        let (from_m, to_m) = (height_m(&line.points[segment]), height_m(&line.points[next]));
        for drawn_line in 0..LINES_PER_SEGMENT {
            for end in [drawn_line, drawn_line + 1] {
                let share = end as f32 / LINES_PER_SEGMENT as f32;
                let [x, y, z] = curve
                    .place_at(segment, f64::from(share))
                    .as_vec3()
                    .to_array();
                ends.extend([x, y, z, from_m + (to_m - from_m) * share, drawn.flow]);
            }
        }
    }
    ends
}

/// How high a sample's top stands, the sea's where the sea covers ground under it.
fn surface_elevation_m(ground: &PlanetGround, sample: usize) -> i16 {
    let top_m = ground.elevation_m(sample);
    if ground.is_sea(sample) {
        top_m.max(SEA_LEVEL_M)
    } else {
        top_m
    }
}

fn cells(grid: CubeGrid) -> impl Iterator<Item = (Face, u32, u32)> {
    let side = grid.cells_per_side();
    Face::ALL.into_iter().flat_map(move |face| {
        (0..side).flat_map(move |row| (0..side).map(move |column| (face, row, column)))
    })
}

/// For every cell of `globe` in grid order, the sample of `source` whose cell the globe cell's
/// middle falls in.
pub fn middle_samples(source: CubeGrid, globe: CubeGrid) -> Vec<usize> {
    cells(globe)
        .map(|(face, row, column)| {
            let (face, row, column) =
                source.sample_containing(globe.sample_direction(face, row, column));
            source.sample_index(face, row, column)
        })
        .collect()
}

/// How many corners a grid's cells have, each face counting its own edges' corners.
pub fn corner_count(grid: CubeGrid) -> usize {
    Face::ALL.len() * (grid.cells_per_side() as usize + 1).pow(2)
}

/// The height at every cell corner in whole metres: the mean of the cells that meet there, four
/// of them or three at a corner of the cube. Face by face, row by row, a face holding one more
/// corner each way than it has cells. Two faces give the corners of the edge they share the
/// same heights, so the ground drawn from them has no cracks.
pub fn corner_heights_m(grid: CubeGrid, cell_heights_m: &[f32]) -> Vec<i16> {
    let side = grid.cells_per_side();
    let mut heights_m = Vec::with_capacity(corner_count(grid));
    for face in Face::ALL {
        for row in 0..=side {
            for column in 0..=side {
                let meeting = grid.samples_meeting_at_corner(face, row, column);
                let sum_m: f64 = meeting
                    .iter()
                    .map(|&cell| f64::from(cell_heights_m[cell]))
                    .sum();
                heights_m.push((sum_m / meeting.len() as f64).round() as i16);
            }
        }
    }
    heights_m
}

fn mean(values: impl Iterator<Item = f64>) -> Option<f64> {
    let (sum, count) = values.fold((0.0, 0usize), |(sum, count), value| {
        (sum + value, count + 1)
    });
    (count > 0).then(|| sum / count as f64)
}

fn top_rock<'a>(column: &Column<'a>) -> Option<&'a str> {
    (0..column.len())
        .find(|&index| column.form_name(index) == Some(SOLID_FORM))
        .and_then(|index| column.material_name(index))
}

/// The soil or loose ground a column has for its top under any ice, none where that top is
/// rock or the column is ice all the way down.
fn top_soil(column: &Column<'_>) -> Option<Stratum> {
    let top = column.ice_strata_count();
    let stratum = (top < column.len()).then(|| column.stratum(top))?;
    stratum
        .form
        .is_some_and(|form| form.is_soil() || form.is_loose())
        .then_some(stratum)
}

/// The layers a planet's columns give: the rock at the top, what the ground's top is, how deep
/// its soil is and how stony, rich in carbon and rusted where those are recorded, the wear,
/// the plate's sharper bend and the deepest rock's strain, its two amounts together.
fn column_layers(columns: &[Column<'_>], recorded: RecordedTraits) -> Vec<Layer> {
    let measure = |name, unit, is_signed, value: &dyn Fn(&Column<'_>) -> Option<f32>| {
        let values: Vec<Option<f64>> = columns
            .iter()
            .map(|column| value(column).map(f64::from))
            .collect();
        Layer::measure(name, unit, is_signed, &values)
    };
    let soil_trait = |name, is_recorded: bool, amount: &dyn Fn(Traits) -> u8| {
        let amount_of = |column: &Column<'_>| Some(f32::from(amount(top_soil(column)?.traits)));
        is_recorded
            .then(|| measure(name, TRAIT_UNIT, false, &amount_of))
            .flatten()
    };
    let top_rocks: Vec<Option<&str>> = columns.iter().map(top_rock).collect();
    let ground_tops: Vec<Option<&str>> = columns
        .iter()
        .map(|column| column.form_name(column.ice_strata_count()))
        .collect();
    [
        Layer::kinds("top rock", &top_rocks),
        Layer::kinds("top of the ground", &ground_tops),
        measure("soil depth", "m", false, &|column| {
            let has_ground = column.ice_strata_count() < column.len();
            let soil_depth_m = top_soil(column).map_or(Some(0.0), |soil| soil.thickness_m);
            soil_depth_m.filter(|_| has_ground)
        }),
        soil_trait("soil stoniness", recorded.stony, &|traits| traits.stony),
        soil_trait("soil carbon", recorded.carbon, &|traits| traits.carbon),
        soil_trait("soil rust", recorded.rust, &|traits| traits.rust),
        measure("wearing rate", "m/My", false, &|column| {
            column.state().erosion_rate_m_per_my
        }),
        measure("worn off", "m", false, &|column| {
            column.state().eroded_thickness_m
        }),
        measure("bend, the sharper curvature", "1/m", true, &|column| {
            column.state().bend.map(|bend| bend.curvature_along_per_m)
        }),
        measure("strain of the deepest rock", "log", true, &|column| {
            let strain = column.strata().last()?.strain?;
            Some(strain.log_shortening_along + strain.log_shortening_across)
        }),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// A field as a layer on a grid: a field of kinds by its first layer's names, a measure by the
/// mean of its layers at each cell.
fn field_layer(field: &Field, grid: CubeGrid) -> Option<Layer> {
    let description = field.description();
    let samples = middle_samples(description.grid(), grid);
    let layer_count = description.layer_count as usize;
    if description.category_names.is_empty() {
        let values: Vec<Option<f64>> = samples
            .iter()
            .map(|&sample| mean((0..layer_count).filter_map(|layer| field.value(layer, sample))))
            .collect();
        let name = if layer_count > 1 {
            format!("{}, mean of its {layer_count} layers", description.name)
        } else {
            description.name.clone()
        };
        return Layer::measure(&name, &description.unit, false, &values);
    }
    let kinds: Vec<Option<&str>> = samples
        .iter()
        .map(|&sample| {
            let number = field.value(0, sample)? as usize;
            let name = description.category_names.get(number.checked_sub(1)?)?;
            Some(name.as_str())
        })
        .collect();
    Layer::kinds(&description.name, &kinds)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};
    use std::io::Cursor;

    use wildeplanet_format::orbit::Orbit;
    use wildeplanet_format::planet::PlanetReader;
    use wildeplanet_format::planet::SectionKind;
    use wildeplanet_format::point_landforms::PointLandform;
    use wildeplanet_format::test_planet;
    use wildeplanet_format::water::WaterBody;

    use super::*;

    const RADIUS_M: u32 = 166_886;
    const SEED: u32 = 1;

    fn layer_names(globe: &Globe) -> Vec<&str> {
        globe
            .layers
            .iter()
            .map(|layer| layer.name.as_str())
            .collect()
    }

    #[test]
    fn a_globe_cell_takes_the_sample_at_its_middle() {
        let (source, globe) = (CubeGrid::new(12), CubeGrid::new(4));
        let samples = middle_samples(source, globe);
        for (cell, (face, row, column)) in cells(globe).enumerate() {
            assert_eq!(
                samples[cell],
                source.sample_index(face, 3 * row + 1, 3 * column + 1)
            );
        }
    }

    #[test]
    fn faces_give_the_corners_of_an_edge_they_share_the_same_heights() {
        let grid = CubeGrid::new(6);
        let cell_heights_m: Vec<f32> = (0..grid.sample_count())
            .map(|cell| (cell * 7_919 % 1_000) as f32)
            .collect();
        let heights_m = corner_heights_m(grid, &cell_heights_m);
        let side = grid.cells_per_side();
        let mut by_place: BTreeMap<[i64; 3], Vec<i16>> = BTreeMap::new();
        let mut corner = 0;
        for face in Face::ALL {
            for row in 0..=side {
                for column in 0..=side {
                    let place = grid
                        .direction_at(face, f64::from(column), f64::from(row))
                        .to_array()
                        .map(|part| (part * 1e6).round() as i64);
                    by_place.entry(place).or_default().push(heights_m[corner]);
                    corner += 1;
                }
            }
        }
        let shared: Vec<&Vec<i16>> = by_place.values().filter(|held| held.len() > 1).collect();
        assert!(!shared.is_empty());
        for held in shared {
            assert!(held.iter().all(|&height_m| height_m == held[0]), "{held:?}");
        }
    }

    #[test]
    fn a_corner_inside_a_face_stands_at_the_mean_of_its_four_cells() {
        let grid = CubeGrid::new(2);
        let mut cell_heights_m = vec![0.0; grid.sample_count()];
        for (cell, height_m) in [(0, 10.0), (1, 20.0), (2, 30.0), (3, 60.0)] {
            cell_heights_m[cell] = height_m;
        }
        let heights_m = corner_heights_m(grid, &cell_heights_m);
        let corners_per_side = grid.cells_per_side() as usize + 1;
        assert_eq!(heights_m[corners_per_side + 1], 30);
    }

    fn earth_planet(name: &str, grid: CubeGrid) -> PlanetGround {
        test_planet::planet(name, SEED, RADIUS_M, grid, &Orbit::EARTH).unwrap()
    }

    #[test]
    fn a_globe_is_no_wider_than_its_planet() {
        let ground = earth_planet("narrow", CubeGrid::new(8));
        assert_eq!(Globe::new(&ground, &[], 512).grid, CubeGrid::new(8));
        assert_eq!(Globe::new(&ground, &[], 4).grid, CubeGrid::new(4));
    }

    #[test]
    fn a_globe_has_the_layers_its_planet_knows_and_no_others() {
        let mut file = Vec::new();
        test_planet::write(
            "whole",
            SEED,
            RADIUS_M,
            CubeGrid::new(16),
            &Orbit::EARTH,
            &mut file,
        )
        .unwrap();
        let ground = PlanetGround::read(Cursor::new(&file)).unwrap();
        let mut planet = PlanetReader::open(Cursor::new(&file)).unwrap();
        let field_names: Vec<String> = planet
            .entries()
            .iter()
            .filter(|entry| entry.kind == SectionKind::Field)
            .map(|entry| entry.name.clone())
            .collect();
        let fields: Vec<Field> = field_names
            .iter()
            .map(|name| planet.read_field(name).unwrap().unwrap())
            .collect();

        let without_fields = Globe::new(&ground, &[], 16);
        assert!(layer_names(&without_fields).contains(&"wearing rate"));
        assert!(!layer_names(&without_fields).contains(&"biome"));

        let with_fields = Globe::new(&ground, &fields, 16);
        assert!(layer_names(&with_fields).contains(&"biome"));
        assert!(field_names.iter().any(|name| name == drains_to::NAME));
        assert!(!layer_names(&with_fields).contains(&drains_to::NAME));
        let fields_that_measure = fields.len() - 1;
        assert_eq!(
            with_fields.layers.len(),
            without_fields.layers.len() + fields_that_measure
        );
        for layer in &with_fields.layers {
            assert_eq!(layer.steps.len(), with_fields.grid.sample_count());
        }
    }

    #[test]
    fn a_bodys_outline_is_a_line_a_side_at_its_waters_height_told_apart_from_a_reach() {
        const WATER_ELEVATION_M: f32 = 250.0;
        let ground = earth_planet("lake", CubeGrid::new(8));
        let water = Water {
            reaches: Vec::new(),
            bodies: vec![WaterBody {
                outline: vec![[1.0, 0.0, 0.0], [1.0, 0.1, 0.0], [1.0, 0.0, 0.1]],
                water_elevation_m: WATER_ELEVATION_M,
                outlet: None,
            }],
        };
        let ends = Globe::new(&ground, &[], 8)
            .with_water(&water)
            .watercourse_line_ends;
        let ends: Vec<&[f32]> = ends.chunks(WATERCOURSE_LINE_END_NUMBERS).collect();
        let ends_of_three_sides = 6;
        assert_eq!(ends.len(), ends_of_three_sides);
        for end in ends {
            assert_eq!(end[3..], [WATER_ELEVATION_M, OUTLINE_FLOW]);
        }
    }

    #[test]
    fn each_drawn_kind_is_drawn_at_its_height_told_apart_and_another_kind_is_not_drawn() {
        const TOP_M: f32 = 900.0;
        const FOOT_M: f32 = 100.0;
        let ground = earth_planet("landforms", CubeGrid::new(8));
        let point = |y: f32| LandformPoint {
            direction: [1.0, y, 0.0],
            top_elevation_m: TOP_M,
            foot_elevation_m: FOOT_M,
        };
        let line = |kind: u8| LandformLine {
            kind,
            is_closed: false,
            points: vec![point(0.0), point(0.1)],
        };
        let mut kinds = vec!["terrace edge".to_owned()];
        kinds.extend(DRAWN_LANDFORMS.iter().map(|drawn| drawn.kind.to_owned()));
        let landforms = Landforms {
            lines: (0..kinds.len() as u8).map(line).collect(),
            kinds,
        };
        let drawn_ends = Globe::new(&ground, &[], 8)
            .with_landforms(&landforms)
            .landform_line_ends;
        assert_eq!(drawn_ends.len(), DRAWN_LANDFORMS.len());
        for (drawn, ends) in DRAWN_LANDFORMS.iter().zip(drawn_ends) {
            let ends: Vec<&[f32]> = ends.chunks(WATERCOURSE_LINE_END_NUMBERS).collect();
            let ends_of_one_segment = 2 * LINES_PER_SEGMENT as usize;
            assert_eq!(ends.len(), ends_of_one_segment, "{}", drawn.kind);
            let height_m = if drawn.is_drawn_at_top { TOP_M } else { FOOT_M };
            for end in ends {
                assert_eq!(end[3..], [height_m, drawn.flow]);
            }
        }
    }

    #[test]
    fn every_drawn_landform_kind_has_a_flow_of_its_own_below_any_reachs() {
        let flows: HashSet<i32> = DRAWN_LANDFORMS
            .iter()
            .map(|drawn| drawn.flow as i32)
            .chain(DRAWN_POINT_LANDFORMS.iter().map(|drawn| drawn.flow as i32))
            .chain([OUTLINE_FLOW as i32])
            .collect();
        assert_eq!(flows.len(), DRAWN_LANDFORMS.len() + DRAWN_POINT_LANDFORMS.len() + 1);
        assert!(flows.iter().all(|&flow| flow < 0));
    }

    #[test]
    fn each_drawn_point_kind_is_a_dot_at_its_elevation_and_another_kind_is_not_drawn() {
        let ground = earth_planet("points", CubeGrid::new(8));
        let mut kinds = vec!["vent".to_owned()];
        kinds.extend(DRAWN_POINT_LANDFORMS.iter().map(|drawn| drawn.kind.to_owned()));
        let elevation_m = |kind: u8| 1_000.0 * f32::from(kind + 1);
        let points = PointLandforms {
            points: (0..kinds.len() as u8)
                .map(|kind| PointLandform {
                    kind,
                    direction: [1.0, 0.0, 0.0],
                    elevation_m: elevation_m(kind),
                })
                .collect(),
            kinds,
        };
        let drawn_ends = Globe::new(&ground, &[], 8)
            .with_point_landforms(&points)
            .point_landform_ends;
        assert_eq!(drawn_ends.len(), DRAWN_POINT_LANDFORMS.len());
        for (drawn, ends) in DRAWN_POINT_LANDFORMS.iter().zip(drawn_ends) {
            let kind = points.kind_number(drawn.kind).unwrap();
            assert_eq!(ends, [1.0, 0.0, 0.0, elevation_m(kind), drawn.flow], "{}", drawn.kind);
        }
    }

    #[test]
    fn the_sea_is_drawn_over_the_sea_cells_and_its_surface_stands_at_the_seas_level() {
        let ground = earth_planet("wet", CubeGrid::new(16));
        let globe = Globe::new(&ground, &[], 16);
        for (cell, &is_sea) in globe.is_sea.iter().enumerate() {
            assert_eq!(is_sea == 1, ground.is_sea(cell));
            let surface_m = surface_elevation_m(&ground, cell);
            if ground.is_sea(cell) {
                assert_eq!(surface_m, SEA_LEVEL_M.max(ground.elevation_m(cell)));
            } else {
                assert_eq!(surface_m, ground.elevation_m(cell));
            }
        }
        assert!(globe.is_sea.contains(&0) && globe.is_sea.contains(&1));
    }
}
