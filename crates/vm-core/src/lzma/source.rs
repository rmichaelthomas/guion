//! Where compressed bytes come from: a slice already in memory, or a reader that is asked for
//! no more than the next piece needs.

use super::decode::truncated;
use crate::compress::{failure, CompressFailure};
use std::io::Read;

pub trait Source {
    /// The next `n` bytes, which are consumed.
    fn take(&mut self, n: usize) -> Result<&[u8], CompressFailure>;
    /// True when no byte is left.
    fn at_end(&mut self) -> bool;
    /// Up to `max` more bytes, which are consumed; an empty slice means the input has ended.
    fn take_some(&mut self, max: usize) -> Result<&[u8], CompressFailure>;
}

pub struct SliceSource<'a> {
    pub data: &'a [u8],
    pub pos: usize,
}

impl<'a> SliceSource<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        SliceSource { data, pos: 0 }
    }
}

impl Source for SliceSource<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], CompressFailure> {
        if self.data.len() - self.pos < n {
            self.pos = self.data.len();
            return Err(truncated());
        }
        let piece = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(piece)
    }

    fn at_end(&mut self) -> bool {
        self.pos >= self.data.len()
    }

    fn take_some(&mut self, max: usize) -> Result<&[u8], CompressFailure> {
        let end = self.data.len().min(self.pos.saturating_add(max));
        let piece = &self.data[self.pos..end];
        self.pos = end;
        Ok(piece)
    }
}

pub struct ReadSource<R: Read> {
    reader: R,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    pub io_error: Option<std::io::Error>,
    eof: bool,
}

impl<R: Read> ReadSource<R> {
    pub fn new(reader: R) -> Self {
        ReadSource {
            reader,
            buf: vec![0; 1 << 16],
            pos: 0,
            end: 0,
            io_error: None,
            eof: false,
        }
    }

    /// Reads until `n` bytes are buffered, or the input ends.
    fn fill(&mut self, n: usize) {
        if self.end - self.pos >= n {
            return;
        }
        if self.pos > 0 {
            self.buf.copy_within(self.pos..self.end, 0);
            self.end -= self.pos;
            self.pos = 0;
        }
        if self.buf.len() < n {
            self.buf.resize(n, 0);
        }
        while self.end < n && !self.eof {
            let room = self.buf.len();
            match self.reader.read(&mut self.buf[self.end..room]) {
                Ok(0) => self.eof = true,
                Ok(count) => self.end += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => {
                    self.io_error = Some(error);
                    self.eof = true;
                }
            }
        }
    }
}

impl<R: Read> Source for ReadSource<R> {
    fn take(&mut self, n: usize) -> Result<&[u8], CompressFailure> {
        self.fill(n);
        if self.end - self.pos < n {
            if let Some(error) = &self.io_error {
                return Err(failure(
                    "E_COMPRESS_IO",
                    format!("the compressed data could not be read: {error}"),
                ));
            }
            self.pos = self.end;
            return Err(truncated());
        }
        let piece = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(piece)
    }

    fn at_end(&mut self) -> bool {
        self.fill(1);
        self.end == self.pos
    }

    fn take_some(&mut self, max: usize) -> Result<&[u8], CompressFailure> {
        self.fill(1);
        if self.end == self.pos {
            if let Some(error) = &self.io_error {
                return Err(failure(
                    "E_COMPRESS_IO",
                    format!("the compressed data could not be read: {error}"),
                ));
            }
            return Ok(&[]);
        }
        let count = max.min(self.end - self.pos);
        let piece = &self.buf[self.pos..self.pos + count];
        self.pos += count;
        Ok(piece)
    }
}
