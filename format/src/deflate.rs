//! Deflate across cores: one deflate stream any inflater reads, made of chunks deflated apart.
//!
//! The bytes are cut every [`CHUNK_BYTES`] from the stream's start. Each chunk is deflated on
//! its own, with nothing remembered from the chunk before, and ends on a whole byte, so the
//! deflated chunks laid end to end are one stream. Where the cuts fall depends only on the bytes
//! written, never on how they were handed over or how many cores deflated them, so the same
//! planet is the same file on every machine.

use std::io::{self, Write};

use flate2::{Compress, Compression, FlushCompress, Status};

/// The bytes deflated as one chunk. Chosen: a chunk starts with nothing remembered, which costs
/// less the longer the chunk, and a writer holds one chunk for each core.
const CHUNK_BYTES: usize = 1 << 22;

/// A writer that deflates what it is given, chunk by chunk across cores, into `to`.
pub(crate) struct ParallelDeflater<W: Write> {
    to: W,
    /// The bytes handed over and not yet deflated.
    pending: Vec<u8>,
    /// How many chunks are deflated at once.
    chunks_per_batch: usize,
}

impl<W: Write> ParallelDeflater<W> {
    pub(crate) fn new(to: W) -> Self {
        Self {
            to,
            pending: Vec::new(),
            chunks_per_batch: thread_count(),
        }
    }

    /// Deflates what is left, closes the stream and hands back what it was written into.
    pub(crate) fn finish(mut self) -> io::Result<W> {
        self.deflate_whole_chunks()?;
        let last = deflate_chunk(&self.pending, ChunkEnd::Stream)?;
        self.to.write_all(&last)?;
        Ok(self.to)
    }

    /// Deflates every whole chunk pending, a batch at a time across threads, and writes them
    /// in their order.
    fn deflate_whole_chunks(&mut self) -> io::Result<()> {
        let len = self.pending.len() / CHUNK_BYTES * CHUNK_BYTES;
        let chunks: Vec<&[u8]> = self.pending[..len].chunks(CHUNK_BYTES).collect();
        for batch in chunks.chunks(self.chunks_per_batch) {
            let deflate = |_: &mut (), chunk: &&[u8]| deflate_chunk(chunk, ChunkEnd::Chunk);
            for deflated in map_in_parallel(batch, self.chunks_per_batch, || (), deflate) {
                self.to.write_all(&deflated?)?;
            }
        }
        self.pending.drain(..len);
        Ok(())
    }
}

/// How many threads this machine runs at once.
pub(crate) fn thread_count() -> usize {
    std::thread::available_parallelism().map_or(1, |cores| cores.get())
}

/// What `map` makes of each item, in the items' order, the items shared out evenly among at most
/// `threads` threads. Each thread makes one scratch value with `new_scratch` and hands it to
/// `map` for every item of its share, so room taken for one item serves the next.
pub(crate) fn map_in_parallel<T: Sync, S, U: Send>(
    items: &[T],
    threads: usize,
    new_scratch: impl Fn() -> S + Sync,
    map: impl Fn(&mut S, &T) -> U + Sync,
) -> Vec<U> {
    let map_share = |share: &[T]| {
        let mut scratch = new_scratch();
        share
            .iter()
            .map(|item| map(&mut scratch, item))
            .collect::<Vec<U>>()
    };
    let items_per_thread = items.len().div_ceil(threads.max(1)).max(1);
    if items.len() <= items_per_thread {
        return map_share(items);
    }
    std::thread::scope(|scope| {
        let map_share = &map_share;
        let threads: Vec<_> = items
            .chunks(items_per_thread)
            .map(|share| scope.spawn(move || map_share(share)))
            .collect();
        threads
            .into_iter()
            .flat_map(|thread| {
                thread
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

impl<W: Write> Write for ParallelDeflater<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.pending.extend_from_slice(bytes);
        if self.pending.len() >= self.chunks_per_batch * CHUNK_BYTES {
            self.deflate_whole_chunks()?;
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.to.flush()
    }
}

/// How a deflated chunk ends: on a whole byte with more to follow, or as the stream's last.
#[derive(Clone, Copy)]
enum ChunkEnd {
    Chunk,
    Stream,
}

/// The least the room for a deflated chunk grows by.
const MIN_OUTPUT_GROWTH_BYTES: usize = 1 << 12;

/// Deflates a chunk from nothing remembered. Deflate's flush is done only when it returns with
/// room to spare, so the chunk is given more room until it does: a flush cut off by a full
/// buffer leaves the chunk ending partway through a byte, and the next chunk unreadable.
fn deflate_chunk(chunk: &[u8], end: ChunkEnd) -> io::Result<Vec<u8>> {
    let mut compress = Compress::new(Compression::default(), false);
    let mut deflated = Vec::with_capacity(chunk.len() / 2 + MIN_OUTPUT_GROWTH_BYTES);
    let flush = match end {
        ChunkEnd::Chunk => FlushCompress::Sync,
        ChunkEnd::Stream => FlushCompress::Finish,
    };
    loop {
        let consumed = compress.total_in() as usize;
        let status = compress
            .compress_vec(&chunk[consumed..], &mut deflated, flush)
            .map_err(io::Error::other)?;
        let all_consumed = compress.total_in() as usize == chunk.len();
        let done = match end {
            ChunkEnd::Stream => status == Status::StreamEnd,
            ChunkEnd::Chunk => all_consumed && deflated.len() < deflated.capacity(),
        };
        if done {
            return Ok(deflated);
        }
        deflated.reserve(deflated.capacity().max(MIN_OUTPUT_GROWTH_BYTES));
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;

    use flate2::read::DeflateDecoder;

    use super::*;

    /// Bytes that deflate to something, neither all alike nor without pattern.
    fn patterned_bytes(len: usize) -> Vec<u8> {
        (0..len)
            .map(|index| ((index / 7) ^ (index / 1013)) as u8)
            .collect()
    }

    fn deflate_in_pieces(bytes: &[u8], piece_len: usize, chunks_per_batch: usize) -> Vec<u8> {
        let mut deflater = ParallelDeflater::new(Vec::new());
        deflater.chunks_per_batch = chunks_per_batch;
        for piece in bytes.chunks(piece_len) {
            deflater.write_all(piece).unwrap();
        }
        deflater.finish().unwrap()
    }

    fn inflate(deflated: &[u8]) -> Vec<u8> {
        let mut inflated = Vec::new();
        DeflateDecoder::new(deflated)
            .read_to_end(&mut inflated)
            .unwrap();
        inflated
    }

    #[test]
    fn items_mapped_across_threads_come_back_in_their_order() {
        let items: Vec<usize> = (0..1_000).collect();
        let doubled: Vec<usize> = items.iter().map(|item| item * 2).collect();
        for threads in [0, 1, 3, 7, 2_000] {
            let mapped = map_in_parallel(&items, threads, || (), |_, item| item * 2);
            assert!(mapped == doubled, "{threads} threads");
        }
        assert!(map_in_parallel(&[] as &[usize], 4, || (), |_, item| *item).is_empty());
    }

    #[test]
    fn a_thread_keeps_one_scratch_value_for_all_its_items() {
        let items: Vec<usize> = (0..100).collect();
        let items_seen_before = |seen: &mut usize, _: &usize| {
            *seen += 1;
            *seen - 1
        };
        let serial = map_in_parallel(&items, 1, || 0, items_seen_before);
        assert!(
            serial == items,
            "one thread sees every item with one scratch value"
        );
        let shared_out = map_in_parallel(&items, 4, || 0, items_seen_before);
        assert!(shared_out.iter().filter(|&&seen| seen == 0).count() == 4);
        assert!(shared_out.iter().all(|&seen| seen < 25));
    }

    #[test]
    fn chunks_deflated_apart_inflate_as_one_stream() {
        for len in [0, 1, CHUNK_BYTES - 1, CHUNK_BYTES, 3 * CHUNK_BYTES + 12_345] {
            let bytes = patterned_bytes(len);
            assert!(
                inflate(&deflate_in_pieces(&bytes, 1 << 16, 2)) == bytes,
                "{len} bytes did not come back as written"
            );
        }
    }

    /// A deflated chunk that just fills the room it was first given must still end on a whole
    /// byte, so chunks that deflate to about half, the room's size, are deflated in every
    /// length near a cut.
    #[test]
    fn a_chunk_ends_on_a_whole_byte_however_nearly_it_fills_its_room() {
        let half_random_bytes = |len: usize| -> Vec<u8> {
            let mut state = 0x9e37_79b9_7f4a_7c15u64;
            (0..len)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 32) as u8 & 0x0f
                })
                .collect()
        };
        let mut chunks_given_more_room = 0;
        for len in (60_000..60_400).step_by(7) {
            let chunk = half_random_bytes(len);
            let mut stream = deflate_chunk(&chunk, ChunkEnd::Chunk).unwrap();
            let first_room = chunk.len() / 2 + MIN_OUTPUT_GROWTH_BYTES;
            chunks_given_more_room += usize::from(stream.capacity() > first_room);
            stream.extend(deflate_chunk(&chunk, ChunkEnd::Stream).unwrap());
            let inflated = inflate(&stream);
            assert!(
                inflated.len() == 2 * len && inflated[..len] == chunk && inflated[len..] == chunk,
                "two chunks of {len} bytes"
            );
        }
        assert!(
            chunks_given_more_room > 0,
            "no chunk filled the room it was first given"
        );
    }

    #[test]
    fn the_stream_is_the_same_however_it_was_handed_over_and_however_many_cores_deflated_it() {
        let bytes = patterned_bytes(5 * CHUNK_BYTES + 99);
        let one = deflate_in_pieces(&bytes, bytes.len(), 1);
        assert!(one.len() < bytes.len() / 2, "the bytes did not deflate");
        assert!(deflate_in_pieces(&bytes, 777, 3) == one);
        assert!(deflate_in_pieces(&bytes, CHUNK_BYTES, 64) == one);
    }
}
