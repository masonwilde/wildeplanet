//! What a section of lines over the sphere shares with every other: its numbered lines cut into
//! pieces deflated apart, and an index over a grid of tiles of its own saying which lie in or
//! beside each tile, so a reader by place inflates only the pieces it wants.
//!
//! A line is looked at at places no further apart than half the narrowest tile's width, and
//! the tile of each place is taken with the eight round it. So every tile the line crosses is
//! found, with some it only passes near.

use std::io;

use glam::DVec3;

use crate::bytes::{ByteReader, malformed};
use crate::cube::CubeGrid;

/// The tiles a face side of the index a writer is given unless it has reason for another.
pub const DEFAULT_INDEX_CELLS_PER_SIDE: u32 = 128;

/// The most tiles a face side an index has, which bounds what a reader holds for it: eight
/// bytes a tile, 50 MB at this many (worked out).
pub const MAX_INDEX_CELLS_PER_SIDE: u32 = 1024;

/// How many bytes of lines a piece is filled to before the next is begun. A reader after one
/// line inflates this much.
pub(crate) const PIECE_BYTES: usize = 64 * 1024;

/// How much narrower than the widest the narrowest tile of a grid is, at the least
/// (`CubeGrid`: 0.71 beside the middle of a face's edge).
pub(crate) const NARROWEST_TILE_SHARE: f64 = 0.7;

/// How many places a tile's width a line is looked at.
const PLACES_PER_TILE_WIDTH: f64 = 2.0;

/// The tiles sharing a side with a tile, as steps down the rows and along the columns.
pub(crate) const SIDE_STEPS: [(i64, i64); 4] = [(-1, 0), (1, 0), (0, -1), (0, 1)];

/// Refuses an index grid of more than [`MAX_INDEX_CELLS_PER_SIDE`] tiles a face side.
pub(crate) fn check_index_grid(grid: CubeGrid) -> io::Result<()> {
    if grid.cells_per_side() > MAX_INDEX_CELLS_PER_SIDE {
        return Err(malformed("a tile index of no tiles or too many"));
    }
    Ok(())
}

/// The index grid a description stores as its tiles a face side, refusing none and more than
/// [`MAX_INDEX_CELLS_PER_SIDE`].
pub(crate) fn decode_index_grid(rest: &mut ByteReader<'_>) -> io::Result<CubeGrid> {
    let cells_per_side = rest.u32()?;
    if !(1..=MAX_INDEX_CELLS_PER_SIDE).contains(&cells_per_side) {
        return Err(malformed("a tile index of no tiles or too many"));
    }
    Ok(CubeGrid::new(cells_per_side))
}

/// How many steps a stretch between two places of length one is looked at in, so that the
/// places looked at are near enough to find every tile a line between them crosses.
pub(crate) fn step_count(grid: CubeGrid, from: DVec3, to: DVec3) -> u32 {
    let tile_width =
        std::f64::consts::FRAC_PI_2 / f64::from(grid.cells_per_side()) * NARROWEST_TILE_SHARE;
    let apart = tile_width / PLACES_PER_TILE_WIDTH;
    (from.angle_between(to) / apart).ceil().max(1.0) as u32
}

/// The tile a step of rows and columns from a tile reaches, across a face's edge if it runs
/// off.
pub(crate) fn tile_stepped_from(grid: CubeGrid, tile: u32, (down, along): (i64, i64)) -> u32 {
    let (face, row, column) = grid.sample_at(tile as usize);
    let (face, row, column) =
        grid.wrapped_sample(face, i64::from(row) + down, i64::from(column) + along);
    grid.sample_index(face, row, column) as u32
}

/// Adds the tile a place lies in and the eight round it.
pub(crate) fn push_tiles_round(grid: CubeGrid, place: DVec3, into: &mut Vec<u32>) {
    let (face, row, column) = grid.sample_containing(place);
    let tile = grid.sample_index(face, row, column) as u32;
    let steps = (-1..=1).flat_map(|down| (-1..=1).map(move |along| (down, along)));
    into.extend(steps.map(|step| tile_stepped_from(grid, tile, step)));
}

/// The tiles a line through these points runs in or beside, rising, each once. `place_at`
/// gives the line's place a share of the way along the segment from a point to the next.
pub(crate) fn line_tiles(
    grid: CubeGrid,
    points: &[DVec3],
    place_at: impl Fn(usize, f64) -> DVec3,
) -> Vec<u32> {
    let mut tiles = Vec::new();
    for (segment, pair) in points.windows(2).enumerate() {
        let (from, to) = (pair[0].normalize(), pair[1].normalize());
        let steps = step_count(grid, from, to);
        for step in 0..=steps {
            let share = f64::from(step) / f64::from(steps);
            push_tiles_round(grid, place_at(segment, share), &mut tiles);
        }
    }
    tiles.sort_unstable();
    tiles.dedup();
    tiles
}

/// Every line of a piece's bytes, which must be this many.
pub(crate) fn decode_piece<T>(
    bytes: &[u8],
    count: usize,
    decode: impl Fn(&mut ByteReader<'_>) -> io::Result<T>,
) -> io::Result<Vec<T>> {
    let mut rest = ByteReader(bytes);
    let mut decoded = Vec::new();
    while !rest.is_empty() {
        decoded.push(decode(&mut rest)?);
    }
    if decoded.len() != count {
        return Err(malformed("a piece that does not hold what it is said to"));
    }
    Ok(decoded)
}

/// How a numbered list is cut into pieces that follow one another.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PieceRun {
    /// How many there are in all.
    pub(crate) count: u32,
    /// The number of the first in each piece, rising from nought.
    pub(crate) first_numbers: Vec<u32>,
}

impl PieceRun {
    /// Cuts this many into pieces, `encode` appending the one of a number, a new piece begun
    /// once the last holds `piece_bytes`. Gives the pieces' bytes too.
    pub(crate) fn cut(
        count: u32,
        piece_bytes: usize,
        encode: impl Fn(u32, &mut Vec<u8>),
    ) -> (PieceRun, Vec<Vec<u8>>) {
        let mut first_numbers = Vec::new();
        let mut pieces: Vec<Vec<u8>> = Vec::new();
        for number in 0..count {
            if pieces.last().is_none_or(|piece| piece.len() >= piece_bytes) {
                first_numbers.push(number);
                pieces.push(Vec::new());
            }
            encode(number, pieces.last_mut().expect("a piece was begun"));
        }
        let run = PieceRun {
            count,
            first_numbers,
        };
        (run, pieces)
    }

    pub(crate) fn piece_count(&self) -> usize {
        self.first_numbers.len()
    }

    /// A run of this many in this many pieces from a description's first numbers, refusing
    /// first numbers that do not begin at nought and rise within the count, and pieces of
    /// nothing.
    pub(crate) fn decode(
        rest: &mut ByteReader<'_>,
        count: u32,
        piece_count: usize,
    ) -> io::Result<PieceRun> {
        if piece_count.saturating_mul(size_of::<u32>()) > rest.0.len() {
            return Err(malformed("a section in more pieces than it describes"));
        }
        let first_numbers: Vec<u32> = (0..piece_count)
            .map(|_| rest.u32())
            .collect::<io::Result<_>>()?;
        let rises = first_numbers.windows(2).all(|pair| pair[0] < pair[1]);
        let begins_at_nought = first_numbers.first().is_none_or(|&first| first == 0);
        let ends_within = first_numbers.last().is_none_or(|&last| last < count);
        if !rises || !begins_at_nought || !ends_within || (count > 0) != (piece_count > 0) {
            return Err(malformed("pieces that do not follow one another"));
        }
        Ok(PieceRun {
            count,
            first_numbers,
        })
    }

    /// The piece the one of a number lies in and its place among that piece's.
    pub(crate) fn piece_of(&self, number: u32) -> (usize, usize) {
        let piece = self.first_numbers.partition_point(|&first| first <= number) - 1;
        (piece, (number - self.first_numbers[piece]) as usize)
    }

    /// How many a piece holds.
    pub(crate) fn count_in(&self, piece: usize) -> usize {
        let end = self.first_numbers.get(piece + 1).copied();
        (end.unwrap_or(self.count) - self.first_numbers[piece]) as usize
    }
}

/// For each tile of a grid, a list of numbers.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TileLists {
    /// For each tile in grid order, where its list begins in `numbers`, and after the last
    /// tile where they all end.
    starts: Vec<u32>,
    /// The lists one after another, each rising.
    numbers: Vec<u32>,
}

impl TileLists {
    /// The lists of a grid of this many tiles from pairs of a tile and a number in its list.
    pub(crate) fn new(tile_count: usize, mut listed: Vec<(u32, u32)>) -> TileLists {
        listed.sort_unstable();
        let mut starts = vec![0u32; tile_count + 1];
        for &(tile, _) in &listed {
            starts[tile as usize + 1] += 1;
        }
        for tile in 0..tile_count {
            starts[tile + 1] += starts[tile];
        }
        TileLists {
            starts,
            numbers: listed.into_iter().map(|(_, number)| number).collect(),
        }
    }

    pub(crate) fn of_tile(&self, tile: usize) -> &[u32] {
        &self.numbers[self.starts[tile] as usize..self.starts[tile + 1] as usize]
    }

    pub(crate) fn encode(&self, into: &mut Vec<u8>) {
        let numbers = self.starts.iter().chain(&self.numbers);
        into.extend(numbers.flat_map(|number| number.to_le_bytes()));
    }

    /// The next lists of an index's bytes, for this many tiles and of numbers under
    /// `number_count`, refusing bytes that are not a start a tile and one more, starts that
    /// do not rise to the count of what follows, and a number that is not under.
    pub(crate) fn decode(
        rest: &mut ByteReader<'_>,
        tile_count: usize,
        number_count: u32,
    ) -> io::Result<TileLists> {
        let numbers = |count: usize, rest: &mut ByteReader<'_>| {
            if count.saturating_mul(size_of::<u32>()) > rest.0.len() {
                return Err(not_an_index());
            }
            (0..count)
                .map(|_| rest.u32())
                .collect::<io::Result<Vec<u32>>>()
        };
        let starts = numbers(tile_count + 1, rest)?;
        let rises = starts.windows(2).all(|pair| pair[0] <= pair[1]);
        if starts[0] != 0 || !rises {
            return Err(not_an_index());
        }
        let numbers = numbers(starts[tile_count] as usize, rest)?;
        if numbers.iter().any(|&number| number >= number_count) {
            return Err(malformed("a tile index naming one there is not"));
        }
        Ok(TileLists { starts, numbers })
    }
}

/// What a reader says of index bytes that are not an index.
pub(crate) fn not_an_index() -> io::Error {
    malformed("a tile index that is not one")
}
