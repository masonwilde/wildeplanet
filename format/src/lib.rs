//! The `.wp` file a finished planet is saved as, and the equiangular cube grid its samples are
//! laid on. Anything that plays on a planet reads it through this crate alone.
//!
//! Every item is reached through its module and none is re-exported here.

pub mod cube;
pub mod material;
