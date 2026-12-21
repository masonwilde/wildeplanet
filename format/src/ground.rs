//! A planet's ground, cut into blocks a reader inflates one at a time.
//!
//! A block is a square of the planet's cells on one face. It is stored as pieces, each deflated
//! on its own: its surface, how high each cell's top stands, how much ice lies on it and whether
//! the sea covers it, and then its strata in bands by how deep under the solid ground each stratum's top lies.
//! A reader that wants only heights inflates only surfaces, one that wants the shallow ground
//! inflates the first band too, and the deep strata are inflated only where they are asked for.
//!
//! A reader asks either for a block's piece as it is stored, or for a tile: a square of two to
//! some power cells a side, down to a depth, handed back a block at a time.

mod layout;
mod piece;
mod read;
mod write;

#[cfg(test)]
mod tests;

pub use layout::{DEFAULT_FIRST_BAND_DEPTH_M, GroundLayout, SECTION_NAME};
pub use piece::{Band, Surface};
pub use read::{Depth, GroundReader, Patch, PieceSizes};
pub use write::{Block, DeflatedBlock, GroundWriter};
