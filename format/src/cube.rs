//! The six grids a planet's sphere is stored on.
//!
//! A sphere is covered by the faces of a cube blown out onto it, each an ordinary square grid
//! of `cells_per_side` by `cells_per_side` cells. The one awkward thing, stepping off a face,
//! lives in [`CubeGrid::wrapped_sample`]. A cell is named by its row and then its column. A face
//! coordinate is `(u, v)`, `u` counted along a row and `v` down the rows, each from nought to
//! `cells_per_side`. A sample sits at the middle of its cell, so the sample in row `r` and
//! column `c` is at face coordinate `(c + 0.5, r + 0.5)`.
//!
//! The cube is equiangular: equal steps of a face coordinate are equal angles seen from the
//! sphere's centre, so no cell covers more than √2 times another's ground, where a cube blown
//! straight out varies fivefold. The trigonometry is `libm`'s, written in Rust, not the
//! platform's, so every machine places a direction in the same cell.

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4};
use std::io;
use std::sync::Arc;

use glam::DVec3;

use crate::bytes::{ByteReader, malformed};

/// The narrowest spacing a grid is asked for, in metres, so a spacing of nought asks for no
/// endless grid.
const MIN_SPACING_M: f64 = 1e-3;

/// Which of the six grids, named for the direction each looks out along.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Face {
    PlusX,
    MinusX,
    PlusY,
    MinusY,
    PlusZ,
    MinusZ,
}

impl Face {
    /// Every face, in the order they are numbered and stored. This is both the list and the
    /// numbering, so a face written out by hand cannot drift from where it is stored.
    pub const ALL: [Face; 6] = [
        Face::PlusX,
        Face::MinusX,
        Face::PlusY,
        Face::MinusY,
        Face::PlusZ,
        Face::MinusZ,
    ];

    pub fn index(self) -> usize {
        Self::ALL
            .iter()
            .position(|&face| face == self)
            .expect("every face is in ALL")
    }

    /// The direction out of the planet through the face's middle.
    pub fn normal(self) -> DVec3 {
        match self {
            Face::PlusX => DVec3::X,
            Face::MinusX => DVec3::NEG_X,
            Face::PlusY => DVec3::Y,
            Face::MinusY => DVec3::NEG_Y,
            Face::PlusZ => DVec3::Z,
            Face::MinusZ => DVec3::NEG_Z,
        }
    }

    /// The directions the face's columns and its rows are counted along. Not compass
    /// directions: the first crossed with the second is the face's normal, so every face winds
    /// the same way round.
    pub fn axes(self) -> (DVec3, DVec3) {
        match self {
            Face::PlusX => (DVec3::Z, DVec3::NEG_Y),
            Face::MinusX => (DVec3::NEG_Z, DVec3::NEG_Y),
            Face::PlusY => (DVec3::X, DVec3::NEG_Z),
            Face::MinusY => (DVec3::X, DVec3::Z),
            Face::PlusZ => (DVec3::NEG_X, DVec3::NEG_Y),
            Face::MinusZ => (DVec3::X, DVec3::NEG_Y),
        }
    }

    /// The face a direction points most nearly out of. On a seam the comparison picks one, and
    /// the same one every time.
    pub fn from_direction(direction: DVec3) -> Face {
        let (x, y, z) = (direction.x.abs(), direction.y.abs(), direction.z.abs());
        if x >= y && x >= z {
            if direction.x >= 0.0 {
                Face::PlusX
            } else {
                Face::MinusX
            }
        } else if y >= z {
            if direction.y >= 0.0 {
                Face::PlusY
            } else {
                Face::MinusY
            }
        } else if direction.z >= 0.0 {
            Face::PlusZ
        } else {
            Face::MinusZ
        }
    }

    fn from_normal(normal: DVec3) -> Face {
        *Self::ALL
            .iter()
            .find(|face| face.normal() == normal)
            .expect("an axis direction is some face's normal")
    }
}

/// How many samples each face of a cube map has to a side. Six faces of one size, so nothing
/// asks which face a sample is on to know how it is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CubeGrid {
    cells_per_side: u32,
}

impl CubeGrid {
    /// A grid this many samples to a side. A grid always has a cell, so every method here can
    /// divide by its side: nought is taken as one. A file that stores nought is refused where
    /// it is read, before it gets here.
    pub fn new(cells_per_side: u32) -> Self {
        Self {
            cells_per_side: cells_per_side.max(1),
        }
    }

    /// A grid stored as its cells a face side, refusing a grid of none.
    pub(crate) fn decode(from: &mut ByteReader) -> io::Result<Self> {
        match from.u32()? {
            0 => Err(malformed("a grid of no cells")),
            cells_per_side => Ok(Self::new(cells_per_side)),
        }
    }

    /// The coarsest grid of a power of two cells a side whose cells on a sphere of this radius
    /// are none of them wider than `max_cell_width_m`. A power of two so coarser grids divide
    /// it evenly.
    pub fn power_of_two_side_for(radius_m: f64, max_cell_width_m: f64) -> Self {
        let needed = (face_span_m(radius_m) / max_cell_width_m.max(MIN_SPACING_M))
            .ceil()
            .max(1.0) as u32;
        Self::new(needed.next_power_of_two())
    }

    /// How wide the widest cells are on a sphere of this radius: those along a face's middle
    /// lines. Cells narrow toward a face's edges, to 0.71 of this beside the middle of an edge,
    /// and a square covering a cell's mean area is 0.92 of this wide (both worked out: one over
    /// the root of two, and the root of a sixth of the sphere over a quarter turn).
    pub fn max_cell_width_m(self, radius_m: f64) -> f64 {
        face_span_m(radius_m) / f64::from(self.cells_per_side)
    }

    pub fn cells_per_side(self) -> u32 {
        self.cells_per_side
    }

    /// How many samples the six faces hold together.
    pub fn sample_count(self) -> usize {
        Face::ALL.len() * (self.cells_per_side as usize).pow(2)
    }

    /// Where a sample stands in grid order: face by face in [`Face::ALL`]'s order, row by row,
    /// along a row.
    pub fn sample_index(self, face: Face, row: u32, column: u32) -> usize {
        let cells_per_side = self.cells_per_side as usize;
        (face.index() * cells_per_side + row as usize) * cells_per_side + column as usize
    }

    /// The face, row and column of the sample that stands at a place in grid order, which
    /// [`Self::sample_index`] gives back.
    ///
    /// # Panics
    ///
    /// For a place past the grid's last sample.
    pub fn sample_at(self, index: usize) -> (Face, u32, u32) {
        let side = self.cells_per_side as usize;
        let (face, within_face) = (index / (side * side), index % (side * side));
        (
            Face::ALL[face],
            (within_face / side) as u32,
            (within_face % side) as u32,
        )
    }

    /// The direction out through the middle of a face's cell.
    pub fn sample_direction(self, face: Face, row: u32, column: u32) -> DVec3 {
        self.direction_at(face, f64::from(column) + 0.5, f64::from(row) + 0.5)
    }

    /// Where a face coordinate points. On the face it is the direction through that point of the
    /// face's plane; a coordinate run off the face keeps turning at the same pace, so a step of
    /// many samples past an edge still lands about that many samples round the sphere.
    pub fn direction_at(self, face: Face, u: f64, v: f64) -> DVec3 {
        direction_from_turns(
            FaceBasis::new(face),
            self.coordinate_turn(u),
            self.coordinate_turn(v),
        )
    }

    /// [`Self::direction_at`] for every pair of a row of `us` and a column of `vs`, each `v` in
    /// turn and every `u` along it, so `(us[i], vs[j])` comes at `j * us.len() + i`. Bit for bit
    /// the scalar method's directions, with each coordinate's sine and cosine worked out once.
    pub fn directions_at<'a>(
        self,
        face: Face,
        us: &'a [f64],
        vs: &'a [f64],
    ) -> impl Iterator<Item = DVec3> + 'a {
        let basis = FaceBasis::new(face);
        let u_turns: Arc<[(f64, f64)]> = us.iter().map(|&u| self.coordinate_turn(u)).collect();
        vs.iter().flat_map(move |&v| {
            let v_turn = self.coordinate_turn(v);
            let row_turns = Arc::clone(&u_turns);
            (0..row_turns.len()).map(move |i| direction_from_turns(basis, row_turns[i], v_turn))
        })
    }

    /// The sine and cosine of [`Self::coordinate_angle_rad`].
    #[inline]
    fn coordinate_turn(self, coordinate: f64) -> (f64, f64) {
        let angle_rad = self.coordinate_angle_rad(coordinate);
        (libm::sin(angle_rad), libm::cos(angle_rad))
    }

    /// The face a direction falls on and its coordinate there, each from nought to
    /// `cells_per_side`, both ends reached.
    pub fn face_and_coordinates(self, direction: DVec3) -> (Face, f64, f64) {
        let face = Face::from_direction(direction);
        let (u, v) = self.face_coordinates(face, direction);
        (face, u, v)
    }

    /// The sample whose cell a direction falls in: its face, row and column. A direction on a
    /// seam or a cell's side falls in one cell, the same one every time.
    pub fn sample_containing(self, direction: DVec3) -> (Face, u32, u32) {
        let (face, u, v) = self.face_and_coordinates(direction);
        (face, self.cell_index(v), self.cell_index(u))
    }

    /// A direction's coordinate on a face, from the angle it is turned from the face's middle
    /// toward each axis, held to the face.
    pub fn face_coordinates(self, face: Face, direction: DVec3) -> (f64, f64) {
        let (u_axis, v_axis) = face.axes();
        let normal_component = direction.dot(face.normal());
        let cells_per_side = f64::from(self.cells_per_side);
        let coordinate = |axis: DVec3| {
            let angle_rad = libm::atan2(direction.dot(axis), normal_component);
            ((angle_rad / FRAC_PI_4 + 1.0) / 2.0 * cells_per_side).clamp(0.0, cells_per_side)
        };
        (coordinate(u_axis), coordinate(v_axis))
    }

    /// The solid angle a cell of any face covers, exact for a cell whose four sides are great
    /// circles, as every cell's are. The six faces' cells sum to the whole sphere's 4π.
    pub fn cell_solid_angle(self, row: u32, column: u32) -> f64 {
        let plane = |side: u32| libm::tan(self.coordinate_angle_rad(f64::from(side)));
        let (x0, x1, y0, y1) = (plane(column), plane(column + 1), plane(row), plane(row + 1));
        let corner = |x: f64, y: f64| libm::atan(x * y / (1.0 + x * x + y * y).sqrt());
        corner(x1, y1) - corner(x0, y1) - corner(x1, y0) + corner(x0, y0)
    }

    /// How far a face coordinate is turned from the face's middle, in radians, a quarter turn
    /// from one edge of a face to the other. A cell's side at a coordinate stands where the
    /// tangent of this is.
    pub fn coordinate_angle_rad(self, coordinate: f64) -> f64 {
        (coordinate / f64::from(self.cells_per_side) * 2.0 - 1.0) * FRAC_PI_4
    }

    /// The stored sample that stands at a row and column of a face, where either may run off
    /// the face: its face, row and column.
    ///
    /// A sample off an edge is the neighbour's that lies as far in from the seam at the same
    /// place along it, found by carrying the point on the seam itself onto the neighbour. Both
    /// faces read one seam point with the same arithmetic, so a face's padding is exactly the
    /// row its neighbour holds against the edge, and a place on the seam reads the same from
    /// either side.
    ///
    /// Off a corner, where the column and the row both run off the face, only three cells meet
    /// and there is no diagonal cell: the row is held to the face's nearest row and the sample
    /// is the one that column reaches across the edge. A column or row more than a whole face
    /// past an edge is held to the neighbour's far side and goes no further round.
    pub fn wrapped_sample(self, face: Face, row: i64, column: i64) -> (Face, u32, u32) {
        let n = i64::from(self.cells_per_side);
        let inside = |index: i64| (0..n).contains(&index);
        match (inside(column), inside(row)) {
            (true, true) => (face, row as u32, column as u32),
            (false, _) => self.sample_across_edge(face, Axis::U, column, row.clamp(0, n - 1)),
            (true, false) => self.sample_across_edge(face, Axis::V, row, column),
        }
    }

    /// The sample of the neighbouring face reached by running off this face along an axis: its
    /// face, row and column.
    fn sample_across_edge(
        self,
        face: Face,
        axis: Axis,
        index_past_edge: i64,
        index_along_edge: i64,
    ) -> (Face, u32, u32) {
        let n = i64::from(self.cells_per_side);
        let (u_axis, v_axis) = face.axes();
        let toward = match axis {
            Axis::U => u_axis,
            Axis::V => v_axis,
        };
        let (edge, beyond, cells_past_edge) = if index_past_edge < 0 {
            (0.0, -toward, -index_past_edge - 1)
        } else {
            (f64::from(self.cells_per_side), toward, index_past_edge - n)
        };
        let cells_past_edge = cells_past_edge.clamp(0, n - 1);
        let along_edge = index_along_edge as f64 + 0.5;
        let seam = match axis {
            Axis::U => self.direction_at(face, edge, along_edge),
            Axis::V => self.direction_at(face, along_edge, edge),
        };

        let neighbour = Face::from_normal(beyond);
        let (u, v) = self.face_coordinates(neighbour, seam);
        let (neighbour_u_axis, neighbour_v_axis) = neighbour.axes();
        let index_from_seam = |axis: DVec3| {
            if axis == face.normal() {
                Some((n - 1 - cells_past_edge) as u32)
            } else if axis == -face.normal() {
                Some(cells_past_edge as u32)
            } else {
                None
            }
        };
        let (column, row) = match (
            index_from_seam(neighbour_u_axis),
            index_from_seam(neighbour_v_axis),
        ) {
            (Some(column), _) => (column, self.cell_index(v)),
            (None, Some(row)) => (self.cell_index(u), row),
            (None, None) => unreachable!("a neighbour over an edge has an axis toward it"),
        };
        (neighbour, row, column)
    }

    /// The samples whose cells meet at a corner of a face's cells, by `sample_index` in rising
    /// order: four, or three at a corner of the cube. A face has one more corner each way than
    /// it has cells, corner `(row, column)` being the least corner of cell `(row, column)`.
    /// Every face that reaches a corner lists the same samples in the same order.
    pub fn samples_meeting_at_corner(self, face: Face, row: u32, column: u32) -> Vec<usize> {
        let (row, column) = (i64::from(row), i64::from(column));
        let mut meeting: Vec<usize> = [
            (row - 1, column - 1),
            (row - 1, column),
            (row, column - 1),
            (row, column),
        ]
        .into_iter()
        .map(|(row, column)| {
            let (face, row, column) = self.wrapped_sample(face, row, column);
            self.sample_index(face, row, column)
        })
        .collect();
        meeting.sort_unstable();
        meeting.dedup();
        meeting
    }

    /// The cell a face coordinate falls in, the last cell for a coordinate on the face's far
    /// edge.
    fn cell_index(self, coordinate: f64) -> u32 {
        (coordinate.floor() as u32).min(self.cells_per_side - 1)
    }
}

/// How far a face spans along each of its axes on a sphere of this radius: a quarter of the
/// way round.
fn face_span_m(radius_m: f64) -> f64 {
    radius_m * FRAC_PI_2
}

/// The direction a face coordinate points, from the sine and cosine of how far each of its two
/// coordinates is turned. The one place [`CubeGrid::direction_at`] and
/// [`CubeGrid::directions_at`] combine them, so the two agree to the bit.
#[inline]
fn direction_from_turns(basis: FaceBasis, (su, cu): (f64, f64), (sv, cv): (f64, f64)) -> DVec3 {
    (basis.normal * (cu * cv) + basis.u_axis * (su * cv) + basis.v_axis * (cu * sv)).normalize()
}

/// A face's normal and its two axes, looked up once for every direction worked out on it.
#[derive(Clone, Copy)]
struct FaceBasis {
    normal: DVec3,
    u_axis: DVec3,
    v_axis: DVec3,
}

impl FaceBasis {
    fn new(face: Face) -> Self {
        let (u_axis, v_axis) = face.axes();
        Self {
            normal: face.normal(),
            u_axis,
            v_axis,
        }
    }
}

/// One of a face's two axes: `U` counts columns and `V` counts rows.
#[derive(Clone, Copy)]
enum Axis {
    U,
    V,
}

#[cfg(test)]
mod tests {
    use super::*;

    const GRID: CubeGrid = CubeGrid { cells_per_side: 8 };

    fn every_sample() -> impl Iterator<Item = (Face, u32, u32)> {
        let n = GRID.cells_per_side();
        Face::ALL.into_iter().flat_map(move |face| {
            (0..n).flat_map(move |row| (0..n).map(move |column| (face, row, column)))
        })
    }

    #[test]
    fn directions_at_gives_direction_at_bit_for_bit_along_each_row_in_turn() {
        let n = f64::from(GRID.cells_per_side());
        let us = [-1.5, -0.0, 0.0, 0.5, 3.25, n - 0.5, n, n + 0.75];
        let vs = [-0.25, 0.0, 2.5, n, n + 1.0];
        for face in Face::ALL {
            let batched: Vec<DVec3> = GRID.directions_at(face, &us, &vs).collect();
            let scalar: Vec<DVec3> = vs
                .iter()
                .flat_map(|&v| us.iter().map(move |&u| GRID.direction_at(face, u, v)))
                .collect();
            let bits = |directions: &[DVec3]| -> Vec<[u64; 3]> {
                directions
                    .iter()
                    .map(|d| [d.x.to_bits(), d.y.to_bits(), d.z.to_bits()])
                    .collect()
            };
            assert_eq!(bits(&batched), bits(&scalar));
            assert_eq!(GRID.directions_at(face, &[], &vs).count(), 0);
            assert_eq!(GRID.directions_at(face, &us, &[]).count(), 0);
        }
    }

    #[test]
    fn a_sample_is_found_again_from_its_place_in_grid_order() {
        for (face, row, column) in every_sample() {
            let index = GRID.sample_index(face, row, column);
            assert_eq!(GRID.sample_at(index), (face, row, column));
        }
    }

    #[test]
    fn every_faces_axes_and_its_normal_make_a_right_handed_set() {
        for face in Face::ALL {
            let (u_axis, v_axis) = face.axes();
            assert!(u_axis.cross(v_axis).dot(face.normal()) > 0.999, "{face:?}");
        }
    }

    #[test]
    fn the_grid_for_a_widest_cell_is_a_power_of_two_whose_cells_are_no_wider() {
        let radius_m = 1_000_000.0;
        for max_cell_width_m in [500.0, 1_000.0, 4_000.0, 100_000.0] {
            let grid = CubeGrid::power_of_two_side_for(radius_m, max_cell_width_m);
            let side = grid.cells_per_side();
            assert!(
                side.is_power_of_two(),
                "{side} a side for {max_cell_width_m} m"
            );
            assert!(grid.max_cell_width_m(radius_m) <= max_cell_width_m);
            assert!(
                CubeGrid::new(side / 2).max_cell_width_m(radius_m) > max_cell_width_m,
                "{side} a side is finer than {max_cell_width_m} m asks"
            );
        }
        assert_eq!(
            CubeGrid::power_of_two_side_for(0.0, 1_000.0).cells_per_side(),
            1
        );
    }

    #[test]
    fn no_cell_is_wider_than_the_widest_cell_width() {
        let radius_m = 1_000_000.0;
        let widest_m = GRID.max_cell_width_m(radius_m);
        for (face, row, column) in every_sample() {
            let (u, v) = (f64::from(column), f64::from(row));
            let corner = GRID.direction_at(face, u, v);
            for next in [
                GRID.direction_at(face, u + 1.0, v),
                GRID.direction_at(face, u, v + 1.0),
            ] {
                let side_m = radius_m * corner.cross(next).length().atan2(corner.dot(next));
                assert!(
                    side_m <= widest_m * (1.0 + 1e-9),
                    "{face:?} {row} {column} is {side_m} m wide"
                );
            }
        }
    }

    #[test]
    fn the_cells_solid_angles_sum_to_the_whole_sphere() {
        let whole: f64 = every_sample()
            .map(|(_, row, column)| GRID.cell_solid_angle(row, column))
            .sum();
        assert!(
            (whole - 4.0 * std::f64::consts::PI).abs() < 1e-9,
            "the cells cover {whole}"
        );
    }

    #[test]
    fn a_step_along_a_faces_middle_turns_as_far_anywhere_on_or_off_the_face() {
        let n = f64::from(GRID.cells_per_side());
        let step = FRAC_PI_2 / n;
        let middle = n / 2.0;
        for face in Face::ALL {
            for u in [-2.0 * n, -1.0, 0.0, 0.5, middle, n - 1.0, n, 2.0 * n] {
                let here = GRID.direction_at(face, u, middle);
                let next = GRID.direction_at(face, u + 1.0, middle);
                let turned = here.cross(next).length().atan2(here.dot(next));
                assert!(
                    (turned - step).abs() < 1e-12,
                    "{face:?} at {u} turned {turned}"
                );
            }
        }
    }

    #[test]
    fn a_sample_is_placed_back_in_its_own_cell() {
        for (face, row, column) in every_sample() {
            assert_eq!(
                GRID.sample_containing(GRID.sample_direction(face, row, column)),
                (face, row, column)
            );
        }
    }

    #[test]
    fn a_direction_on_a_faces_far_edge_falls_in_a_cell_of_the_grid() {
        let n = GRID.cells_per_side();
        for face in Face::ALL {
            for along in [0.0, 0.5, f64::from(n) / 2.0, f64::from(n)] {
                for on_edge in [
                    GRID.direction_at(face, f64::from(n), along),
                    GRID.direction_at(face, along, f64::from(n)),
                ] {
                    let (_, row, column) = GRID.sample_containing(on_edge);
                    assert!(
                        row < n && column < n,
                        "{face:?} at {along} names cell {row} {column}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_sample_off_an_edge_is_the_neighbours_next_door_and_steps_back() {
        let n = i64::from(GRID.cells_per_side());
        for (face, row, column) in every_sample() {
            let (row, column) = (i64::from(row), i64::from(column));
            for (d_row, d_column) in [(-1, 0), (1, 0), (0, -1), (0, 1)] {
                let (there, there_row, there_column) =
                    GRID.wrapped_sample(face, row + d_row, column + d_column);
                let here = GRID.sample_direction(face, row as u32, column as u32);
                let next = GRID.sample_direction(there, there_row, there_column);
                assert!(here.dot(next) > 0.95, "{face:?} {row} {column} stepped far");
                let stayed =
                    (0..n).contains(&(row + d_row)) && (0..n).contains(&(column + d_column));
                assert_eq!(
                    stayed,
                    there == face,
                    "{face:?} {row} {column} by {d_row} {d_column}"
                );
            }
        }
    }

    #[test]
    fn samples_are_numbered_face_by_face_row_by_row_along_a_row() {
        let mut next = 0;
        for face in Face::ALL {
            for row in 0..GRID.cells_per_side() {
                for column in 0..GRID.cells_per_side() {
                    assert_eq!(GRID.sample_index(face, row, column), next);
                    next += 1;
                }
            }
        }
        assert_eq!(next, GRID.sample_count());
    }

    #[test]
    fn a_sample_more_than_a_face_past_an_edge_is_the_neighbours_farthest() {
        let n = i64::from(GRID.cells_per_side());
        for face in Face::ALL {
            let farthest = GRID.wrapped_sample(face, 1, 2 * n - 1);
            assert_eq!(GRID.wrapped_sample(face, 1, 2 * n + 5), farthest);
            assert_ne!(GRID.wrapped_sample(face, 1, 2 * n - 2), farthest);
            assert_eq!(
                GRID.wrapped_sample(face, -2 * n - 5, 1),
                GRID.wrapped_sample(face, -n, 1)
            );
        }
    }

    #[test]
    fn a_sample_off_a_corner_is_the_one_its_column_reaches_from_the_faces_nearest_row() {
        let n = i64::from(GRID.cells_per_side());
        for face in Face::ALL {
            for (column, row, kept_row) in [(-1, -1, 0), (n, -1, 0), (-1, n, n - 1), (n, n, n - 1)]
            {
                assert_eq!(
                    GRID.wrapped_sample(face, row, column),
                    GRID.wrapped_sample(face, kept_row, column)
                );
            }
        }
    }

    #[test]
    fn every_face_reaching_a_corner_lists_the_same_cells_three_at_a_cube_corner_and_else_four() {
        use std::collections::HashMap;
        let n = GRID.cells_per_side();
        let mut meeting_by_place: HashMap<[i64; 3], Vec<Vec<usize>>> = HashMap::new();
        for face in Face::ALL {
            for row in 0..=n {
                for column in 0..=n {
                    let place = GRID.direction_at(face, f64::from(column), f64::from(row));
                    let key = place.to_array().map(|part| (part * 1.0e6).round() as i64);
                    meeting_by_place
                        .entry(key)
                        .or_default()
                        .push(GRID.samples_meeting_at_corner(face, row, column));
                }
            }
        }
        let mut cube_corners = 0;
        for lists in meeting_by_place.values() {
            assert!(lists.iter().all(|list| list == &lists[0]), "{lists:?}");
            let on_cube_corner = lists.len() == 3;
            cube_corners += usize::from(on_cube_corner);
            assert_eq!(lists[0].len(), if on_cube_corner { 3 } else { 4 });
        }
        assert_eq!(cube_corners, 8);
    }

    #[test]
    fn padding_across_a_seam_is_the_row_the_neighbour_holds_against_it_both_ways() {
        let n = i64::from(GRID.cells_per_side());
        for face in Face::ALL {
            for along in 0..n {
                for (row, column) in [(-1, along), (n, along), (along, -1), (along, n)] {
                    let (there, there_row, there_column) = GRID.wrapped_sample(face, row, column);
                    let inward =
                        [(-1, 0), (1, 0), (0, -1), (0, 1)]
                            .into_iter()
                            .find(|(d_row, d_column)| {
                                let (next_row, next_column) = (
                                    i64::from(there_row) + d_row,
                                    i64::from(there_column) + d_column,
                                );
                                !((0..n).contains(&next_row) && (0..n).contains(&next_column))
                                    && GRID.wrapped_sample(there, next_row, next_column).0 == face
                            });
                    let (d_row, d_column) = inward.expect("the padding sample borders the face");
                    let back = GRID.wrapped_sample(
                        there,
                        i64::from(there_row) + d_row,
                        i64::from(there_column) + d_column,
                    );
                    let own = (
                        face,
                        row.clamp(0, n - 1) as u32,
                        column.clamp(0, n - 1) as u32,
                    );
                    assert_eq!(back, own, "{face:?} padding at {row} {column}");
                }
            }
        }
    }
}
