//! A globe written out as one HTML page with everything in it.
//!
//! The page holds a list of what it was given, as JSON, and the numbers themselves, deflated
//! and written as base64: the solid ground's corner heights and then the surface's, each an
//! `i16` in little-endian order, a byte a cell saying where the sea lies, a byte a cell for
//! every layer in the list's order, and the watercourse lines' ends then each drawn landform
//! kind's in the list's order, lines' ends and then dots, each five `f32`.

use std::io::{self, Write};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use flate2::Compression;
use flate2::write::ZlibEncoder;
use serde_json::{Value, json};
use wildeplanet_format::cube::Face;
use wildeplanet_format::planet::Header;

use crate::globe::{
    DRAWN_LANDFORMS, DRAWN_POINT_LANDFORMS, Globe, WATERCOURSE_LINE_END_NUMBERS,
};
use crate::layer::{Layer, Scale};

const TEMPLATE: &str = include_str!("globe_page.html");
const LIST_SLOT: &str = "__GLOBE_LIST__";
const NUMBERS_SLOT: &str = "__GLOBE_NUMBERS__";

fn layer_entry(layer: &Layer) -> Value {
    match &layer.scale {
        Scale::Measure {
            unit,
            least,
            most,
            is_signed,
        } => json!({
            "name": layer.name,
            "unit": unit,
            "least": least,
            "most": most,
            "is_signed": is_signed,
        }),
        Scale::Kinds { names } => json!({ "name": layer.name, "kinds": names }),
    }
}

/// What the page is told of the globe. The faces' directions are written from [`Face`], so the
/// page lays the faces out as the file does.
fn list(header: &Header, globe: &Globe) -> Value {
    let faces: Vec<Value> = Face::ALL
        .iter()
        .map(|face| {
            let (column_axis, row_axis) = face.axes();
            json!({
                "normal": face.normal().to_array(),
                "column_axis": column_axis.to_array(),
                "row_axis": row_axis.to_array(),
            })
        })
        .collect();
    json!({
        "name": header.name,
        "radius_m": header.radius_m,
        "cells_per_side": globe.grid.cells_per_side(),
        "faces": faces,
        "layers": globe.layers.iter().map(layer_entry).collect::<Vec<_>>(),
        "watercourse_line_end_count":
            globe.watercourse_line_ends.len() / WATERCOURSE_LINE_END_NUMBERS,
        "landforms": landform_entries(globe),
    })
}

/// Each drawn landform kind, the lines' then the points', with how many ends it has and
/// whether they are dots or the ends of lines.
fn landform_entries(globe: &Globe) -> Vec<Value> {
    let entry = |kind: &str, ends: &Vec<f32>, is_point: bool| {
        json!({
            "kind": kind,
            "end_count": ends.len() / WATERCOURSE_LINE_END_NUMBERS,
            "is_point": is_point,
        })
    };
    let lines = DRAWN_LANDFORMS
        .iter()
        .zip(&globe.landform_line_ends)
        .map(|(drawn, ends)| entry(drawn.kind, ends, false));
    let points = DRAWN_POINT_LANDFORMS
        .iter()
        .zip(&globe.point_landform_ends)
        .map(|(drawn, ends)| entry(drawn.kind, ends, true));
    lines.chain(points).collect()
}

fn numbers(globe: &Globe) -> Vec<u8> {
    let heights_m = globe
        .solid_corner_heights_m
        .iter()
        .chain(&globe.surface_corner_heights_m);
    let mut numbers: Vec<u8> = heights_m
        .flat_map(|height_m| height_m.to_le_bytes())
        .collect();
    numbers.extend(&globe.is_sea);
    for layer in &globe.layers {
        numbers.extend(&layer.steps);
    }
    numbers.extend(
        globe
            .watercourse_line_ends
            .iter()
            .chain(globe.landform_line_ends.iter().flatten())
            .chain(globe.point_landform_ends.iter().flatten())
            .flat_map(|number| number.to_le_bytes()),
    );
    numbers
}

/// The page of a globe. The list's text cannot close the element it is written in: every `<`
/// in it is written as its JSON escape.
pub fn page(header: &Header, globe: &Globe) -> io::Result<String> {
    let mut deflated = ZlibEncoder::new(Vec::new(), Compression::default());
    deflated.write_all(&numbers(globe))?;
    let numbers = STANDARD.encode(deflated.finish()?);
    let list = list(header, globe).to_string().replace('<', "\\u003c");
    Ok(TEMPLATE
        .replacen(NUMBERS_SLOT, &numbers, 1)
        .replacen(LIST_SLOT, &list, 1))
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use flate2::read::ZlibDecoder;
    use wildeplanet_format::cube::CubeGrid;
    use wildeplanet_format::orbit::Orbit;
    use wildeplanet_format::test_planet;
    use wildeplanet_format::water::{Downstream, Reach, ReachPoint, Water};

    use super::*;
    use crate::globe::{LINES_PER_SEGMENT, corner_count};

    fn between<'a>(page: &'a str, opening: &str) -> &'a str {
        let start = page.find(opening).expect("the page has the element") + opening.len();
        let len = page[start..].find("</script>").expect("the element ends");
        &page[start..start + len]
    }

    fn globe_and_page(name: &str) -> (Globe, String) {
        let ground =
            test_planet::planet(name, 1, 166_886, CubeGrid::new(8), &Orbit::EARTH).unwrap();
        let point = |x: f32, bed_elevation_m: f32| ReachPoint {
            direction: [x, 0.0, 1.0],
            bed_elevation_m,
            flow_m3_per_s: 2.0,
        };
        let rivers = Water {
            reaches: vec![Reach {
                points: vec![point(0.2, 90.0), point(0.1, 40.0), point(0.0, 0.0)],
                downstream: Downstream::Nothing,
            }],
            bodies: Vec::new(),
        };
        let globe = Globe::new(&ground, &[], 8).with_water(&rivers);
        let page = page(&ground.header, &globe).unwrap();
        (globe, page)
    }

    #[test]
    fn the_page_holds_the_heights_the_water_and_every_layer_its_list_names_in_order() {
        let (globe, page) = globe_and_page("listed");
        let list: Value = serde_json::from_str(between(
            &page,
            r#"<script id="list" type="application/json">"#,
        ))
        .unwrap();
        let listed: Vec<&str> = list["layers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|layer| layer["name"].as_str().unwrap())
            .collect();
        let held: Vec<&str> = globe
            .layers
            .iter()
            .map(|layer| layer.name.as_str())
            .collect();
        assert!(!held.is_empty());
        assert_eq!(listed, held);

        let deflated = STANDARD
            .decode(between(
                &page,
                r#"<script id="numbers" type="application/octet-stream">"#,
            ))
            .unwrap();
        let mut inflated = Vec::new();
        ZlibDecoder::new(&deflated[..])
            .read_to_end(&mut inflated)
            .unwrap();
        let heights_len = 2 * size_of::<i16>() * corner_count(globe.grid);
        let cells = globe.grid.sample_count();
        let ends_of_two_segments = 2 * LINES_PER_SEGMENT as usize * 2;
        assert_eq!(list["watercourse_line_end_count"], ends_of_two_segments);
        let rivers_len = ends_of_two_segments * WATERCOURSE_LINE_END_NUMBERS * size_of::<f32>();
        let layers_end = heights_len + cells * (1 + globe.layers.len());
        assert_eq!(inflated.len(), layers_end + rivers_len);
        let first_bed_m = &inflated[layers_end + 3 * size_of::<f32>()..][..size_of::<f32>()];
        assert_eq!(first_bed_m, 90f32.to_le_bytes());
        assert_eq!(
            inflated[..size_of::<i16>()],
            globe.solid_corner_heights_m[0].to_le_bytes()
        );
        assert_eq!(inflated[heights_len..heights_len + cells], globe.is_sea);
        let last_layer = &inflated[layers_end - cells..layers_end];
        assert_eq!(last_layer, globe.layers.last().unwrap().steps);
    }

    #[test]
    fn a_planets_name_cannot_close_the_element_the_list_is_written_in() {
        let (_, page) = globe_and_page("</script><script>alert(1)</script>");
        assert!(!page.contains("</script><script>alert(1)"));
        let list: Value = serde_json::from_str(between(
            &page,
            r#"<script id="list" type="application/json">"#,
        ))
        .unwrap();
        assert_eq!(list["name"], "</script><script>alert(1)</script>");
    }
}
