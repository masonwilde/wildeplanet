//! Little-endian numbers and length-prefixed text, written into and read out of bytes.

use std::io;

pub(crate) fn malformed(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Appends text as a `u16` of how many bytes of UTF-8 follow, refusing text too long to count.
pub(crate) fn encode_text(into: &mut Vec<u8>, text: &str) -> io::Result<()> {
    let len = u16::try_from(text.len()).map_err(|_| malformed("text too long to store"))?;
    into.extend_from_slice(&len.to_le_bytes());
    into.extend_from_slice(text.as_bytes());
    Ok(())
}

/// The numbers stored one after another in bytes, each `N` bytes, read by `from_le_bytes` of
/// their type. Bytes left over past the last whole number are not read.
pub(crate) fn decode_numbers<const N: usize, T>(
    bytes: &[u8],
    from_le_bytes: fn([u8; N]) -> T,
) -> Vec<T> {
    bytes
        .chunks_exact(N)
        .map(|chunk| from_le_bytes(chunk.try_into().expect("a chunk of N bytes")))
        .collect()
}

/// Bytes read from their front, refusing to read past their end.
pub(crate) struct ByteReader<'a>(pub(crate) &'a [u8]);

impl<'a> ByteReader<'a> {
    pub(crate) fn array<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let (taken, left) = self
            .0
            .split_first_chunk()
            .ok_or_else(|| malformed("cut short"))?;
        self.0 = left;
        Ok(*taken)
    }

    pub(crate) fn bytes(&mut self, len: usize) -> io::Result<&'a [u8]> {
        let (taken, left) = self
            .0
            .split_at_checked(len)
            .ok_or_else(|| malformed("cut short"))?;
        self.0 = left;
        Ok(taken)
    }

    pub(crate) fn u8(&mut self) -> io::Result<u8> {
        self.array().map(|[byte]| byte)
    }

    pub(crate) fn u16(&mut self) -> io::Result<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub(crate) fn u32(&mut self) -> io::Result<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub(crate) fn u64(&mut self) -> io::Result<u64> {
        self.array().map(u64::from_le_bytes)
    }

    pub(crate) fn f32(&mut self) -> io::Result<f32> {
        self.array().map(f32::from_le_bytes)
    }

    pub(crate) fn f64(&mut self) -> io::Result<f64> {
        self.array().map(f64::from_le_bytes)
    }

    pub(crate) fn text(&mut self) -> io::Result<String> {
        let len = usize::from(self.u16()?);
        String::from_utf8(self.bytes(len)?.to_vec())
            .map_err(|_| malformed("text that is not UTF-8"))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}
