//! The pieces a section in blocks is made of: each deflated on its own, one after another in
//! the section, with how long each is said in the section's description so a reader finds and
//! inflates any one alone.

use std::io::{self, Read, Write};

use flate2::Compression;
use flate2::bufread::DeflateDecoder;
use flate2::write::DeflateEncoder;

use crate::blocks::{BlockId, BlockLayout};
use crate::bytes::{ByteReader, malformed};
use crate::deflate::{map_in_parallel, thread_count};
use crate::planet::TOO_MANY_PIECES;
use crate::read_at::ReadAt;

/// The bytes a section's description takes for a piece: how long it is deflated and inflated,
/// a `u32` each.
pub(crate) const PIECE_LENGTHS_BYTES: usize = 2 * size_of::<u32>();

/// The most times longer deflate's output inflates than it is, from zlib's own account of the
/// format. A piece is given no more room than this before it is inflated, so a file cannot ask
/// for more memory than this many times its own length.
pub(crate) const MAX_INFLATION_RATIO: usize = 1032;

/// How many blocks a thread fills and deflates before the file takes them, so a thread is
/// started for several blocks and not for one. Measured on the test planet's ground at 8,192
/// cells a face (2026-12-12): 98,304 blocks in 12.6 s on 32 threads, 4.1 ms a block on
/// average (worked out).
const BLOCKS_PER_THREAD: usize = 8;

/// How long a section's description is once a pair of lengths for each of its pieces follows
/// what it opens with, refusing more pieces than can be counted.
pub(crate) fn description_len_with_pieces(
    piece_count: usize,
    opening_len: usize,
) -> io::Result<usize> {
    piece_count
        .checked_mul(PIECE_LENGTHS_BYTES)
        .and_then(|len| len.checked_add(opening_len))
        .ok_or_else(|| malformed(TOO_MANY_PIECES))
}

/// Refuses every block being asked for of a section some of whose blocks are written.
pub(crate) fn check_no_block_written(blocks_written: usize) -> io::Result<()> {
    if blocks_written != 0 {
        return Err(malformed("write_every_block after a block was written"));
    }
    Ok(())
}

/// Maps every block of a layout across threads a batch at a time and hands the results to
/// `write` in the blocks' order, so only a batch is held at once. Each thread keeps one scratch
/// value through a batch.
pub(crate) fn map_blocks_in_batches<S, T: Send>(
    blocks: &BlockLayout,
    new_scratch: impl Fn() -> S + Sync,
    map: impl Fn(&mut S, BlockId) -> io::Result<T> + Sync,
    mut write: impl FnMut(T) -> io::Result<()>,
) -> io::Result<()> {
    let block_ids: Vec<BlockId> = blocks.block_ids().collect();
    let threads = thread_count();
    for batch in block_ids.chunks(threads * BLOCKS_PER_THREAD) {
        let mapped = map_in_parallel(batch, threads, &new_scratch, |scratch, &id| {
            map(scratch, id)
        });
        mapped.into_iter().try_for_each(|result| write(result?))?;
    }
    Ok(())
}

/// One piece deflated, and how many bytes it inflates to. A piece with nothing in it is no
/// bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DeflatedPiece {
    pub(crate) deflated: Vec<u8>,
    pub(crate) inflated_len: u32,
}

impl DeflatedPiece {
    /// These bytes deflated, refusing more than a piece's lengths can say.
    pub(crate) fn new(bytes: &[u8]) -> io::Result<DeflatedPiece> {
        let too_long = || malformed("a block's piece too long to store");
        let inflated_len = u32::try_from(bytes.len()).map_err(|_| too_long())?;
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes)?;
        let deflated = encoder.finish()?;
        u32::try_from(deflated.len()).map_err(|_| too_long())?;
        Ok(DeflatedPiece {
            deflated,
            inflated_len,
        })
    }

    /// Appends the piece's lengths as a section's description lists them.
    pub(crate) fn encode_lengths(&self, into: &mut Vec<u8>) {
        into.extend_from_slice(&(self.deflated.len() as u32).to_le_bytes());
        into.extend_from_slice(&self.inflated_len.to_le_bytes());
    }
}

/// Where a piece lies in the file.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PieceLocation {
    pub(crate) offset: u64,
    pub(crate) deflated_len: u32,
    pub(crate) inflated_len: u32,
}

impl PieceLocation {
    /// Where each of a section's pieces lies, the first at `first_offset`, from the lengths
    /// that end its description, refusing lengths that are not one pair a piece, a piece whose
    /// inflated length `is_inflated_len_allowed` turns down for its place among the pieces, and
    /// lengths that do not sum to the section's. Nothing is inflated and no room is made past
    /// the list itself.
    pub(crate) fn decode_all(
        lengths: &mut ByteReader<'_>,
        piece_count: usize,
        first_offset: u64,
        section_len: u64,
        is_inflated_len_allowed: impl Fn(usize, u32) -> bool,
    ) -> io::Result<Vec<PieceLocation>> {
        if lengths.0.len() / PIECE_LENGTHS_BYTES != piece_count
            || lengths.0.len() % PIECE_LENGTHS_BYTES != 0
        {
            return Err(malformed(
                "a section's pieces are not those its blocks have",
            ));
        }
        let mut offset = first_offset;
        let mut locations = Vec::with_capacity(piece_count);
        for piece in 0..piece_count {
            let (deflated_len, inflated_len) = (lengths.u32()?, lengths.u32()?);
            if !is_inflated_len_allowed(piece, inflated_len) {
                return Err(malformed("a piece longer than its block's cells can fill"));
            }
            locations.push(PieceLocation {
                offset,
                deflated_len,
                inflated_len,
            });
            offset += u64::from(deflated_len);
        }
        if offset - first_offset != section_len {
            return Err(malformed(
                "a section's pieces are not as long as its section",
            ));
        }
        Ok(locations)
    }

    /// The piece's bytes inflated, refusing a piece that does not inflate to the length its
    /// section says.
    pub(crate) fn inflate(&self, from: &impl ReadAt) -> io::Result<Vec<u8>> {
        let (deflated_len, inflated_len) = (self.deflated_len as usize, self.inflated_len as usize);
        let mut deflated = vec![0; deflated_len];
        from.read_exact_at(&mut deflated, self.offset)?;
        let mut bytes =
            Vec::with_capacity(inflated_len.min(deflated_len.saturating_mul(MAX_INFLATION_RATIO)));
        DeflateDecoder::new(deflated.as_slice())
            .take(self.inflated_len as u64 + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() != inflated_len {
            return Err(malformed(
                "a piece does not inflate to what its planet says",
            ));
        }
        Ok(bytes)
    }
}
