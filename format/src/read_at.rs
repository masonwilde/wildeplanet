//! Reads at an offset through a shared reference, so many threads read one file at once.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex, MutexGuard};

/// Bytes read at any offset through a shared reference.
pub trait ReadAt {
    /// Fills `buffer` with the bytes that begin `offset` bytes from the start.
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()>;

    /// How many bytes there are.
    fn len(&self) -> io::Result<u64>;
}

impl ReadAt for File {
    #[cfg(unix)]
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(self, buffer, offset)
    }

    #[cfg(windows)]
    fn read_exact_at(&self, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
        while !buffer.is_empty() {
            match std::os::windows::fs::FileExt::seek_read(self, buffer, offset)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                read => {
                    buffer = &mut buffer[read..];
                    offset += read as u64;
                }
            }
        }
        Ok(())
    }

    fn len(&self) -> io::Result<u64> {
        self.metadata().map(|metadata| metadata.len())
    }
}

impl ReadAt for [u8] {
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        let bytes = usize::try_from(offset)
            .ok()
            .and_then(|offset| self.get(offset..)?.get(..buffer.len()))
            .ok_or(io::ErrorKind::UnexpectedEof)?;
        buffer.copy_from_slice(bytes);
        Ok(())
    }

    fn len(&self) -> io::Result<u64> {
        Ok(<[u8]>::len(self) as u64)
    }
}

impl ReadAt for Vec<u8> {
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        self.as_slice().read_exact_at(buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        ReadAt::len(self.as_slice())
    }
}

impl<R: ReadAt + ?Sized> ReadAt for &R {
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        (**self).read_exact_at(buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        (**self).len()
    }
}

impl<R: ReadAt + ?Sized> ReadAt for Arc<R> {
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        (**self).read_exact_at(buffer, offset)
    }

    fn len(&self) -> io::Result<u64> {
        (**self).len()
    }
}

/// A reader that seeks, read at an offset by one thread at a time behind a lock.
pub struct LockedSeekReader<R>(Mutex<R>);

impl<R: Read + Seek> LockedSeekReader<R> {
    pub fn new(inner: R) -> Self {
        LockedSeekReader(Mutex::new(inner))
    }

    fn lock(&self) -> io::Result<MutexGuard<'_, R>> {
        self.0
            .lock()
            .map_err(|_| io::Error::other("a thread panicked while reading the planet"))
    }
}

impl<R: Read + Seek> ReadAt for LockedSeekReader<R> {
    fn read_exact_at(&self, buffer: &mut [u8], offset: u64) -> io::Result<()> {
        let mut inner = self.lock()?;
        inner.seek(SeekFrom::Start(offset))?;
        inner.read_exact(buffer)
    }

    fn len(&self) -> io::Result<u64> {
        self.lock()?.seek(SeekFrom::End(0))
    }
}

/// A position in a [`ReadAt`], read on from in order and moved by seeking.
pub(crate) struct PositionedReader<'a, R: ?Sized> {
    inner: &'a R,
    position: u64,
    len: u64,
}

impl<'a, R: ReadAt + ?Sized> PositionedReader<'a, R> {
    pub(crate) fn at_start(inner: &'a R) -> io::Result<Self> {
        Ok(PositionedReader {
            inner,
            position: 0,
            len: inner.len()?,
        })
    }
}

impl<R: ReadAt + ?Sized> Read for PositionedReader<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let len = (self.len.saturating_sub(self.position)).min(buffer.len() as u64) as usize;
        self.inner
            .read_exact_at(&mut buffer[..len], self.position)?;
        self.position += len as u64;
        Ok(len)
    }
}

impl<R: ReadAt + ?Sized> Seek for PositionedReader<'_, R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(position) => Some(position),
            SeekFrom::End(by) => self.len.checked_add_signed(by),
            SeekFrom::Current(by) => self.position.checked_add_signed(by),
        };
        self.position = position.ok_or_else(|| {
            io::Error::new(io::ErrorKind::InvalidInput, "sought before the start")
        })?;
        Ok(self.position)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn bytes_are_read_at_any_offset_and_not_past_their_end() {
        let bytes: Vec<u8> = (0..100).collect();
        let mut four = [0; 4];
        bytes.read_exact_at(&mut four, 96).unwrap();
        assert_eq!(four, [96, 97, 98, 99]);
        assert!(bytes.read_exact_at(&mut four, 97).is_err());
        assert!(bytes.read_exact_at(&mut four, u64::MAX).is_err());
        let reader = LockedSeekReader::new(Cursor::new(bytes));
        reader.read_exact_at(&mut four, 10).unwrap();
        reader.read_exact_at(&mut four, 3).unwrap();
        assert_eq!((four, reader.len().unwrap()), ([3, 4, 5, 6], 100));
    }

    #[test]
    fn a_positioned_reader_reads_on_in_order_and_seeks_from_either_end() {
        let bytes: Vec<u8> = (0..100).collect();
        let mut reader = PositionedReader::at_start(&bytes).unwrap();
        reader.seek(SeekFrom::End(-2)).unwrap();
        let mut rest = Vec::new();
        reader.read_to_end(&mut rest).unwrap();
        assert_eq!(rest, [98, 99]);
        reader.seek(SeekFrom::Start(5)).unwrap();
        let mut one = [0];
        reader.read_exact(&mut one).unwrap();
        assert_eq!((one, reader.stream_position().unwrap()), ([5], 6));
        assert!(reader.seek(SeekFrom::Current(-7)).is_err());
    }
}
