//! Streaming inflate: [`InflateReader`] pulls bytes from any `Read`, decodes them through a
//! fixed output buffer and a 32 KiB window, and hands the decoded bytes out in chunks. Memory
//! stays constant however long the stream is. It checks every frame and checksum, counts the
//! bytes it produces and stops at a ceiling.

use super::crc::{adler32_update, crc32_update};
use super::frame::{self, Format};
use super::inflate::{Inflater, Status};
use crate::{failure, inflate_failure, limit_failure, CompressFailure};
use std::io::{self, Read};

const INPUT_BUFFER: usize = 1 << 17;
const OUTPUT_BUFFER: usize = (1 << 20) + (1 << 15);

struct Source<'a> {
    reader: Box<dyn Read + 'a>,
    buf: Vec<u8>,
    pos: usize,
    end: usize,
    eof: bool,
}

impl Source<'_> {
    fn avail(&self) -> &[u8] {
        &self.buf[self.pos..self.end]
    }

    fn consume(&mut self, n: usize) {
        self.pos += n;
    }

    /// Reads until at least `want` bytes are available or the reader is exhausted.
    fn fill(&mut self, want: usize) -> io::Result<()> {
        if self.pos == self.end {
            self.pos = 0;
            self.end = 0;
        }
        while self.end - self.pos < want && !self.eof {
            if self.pos > 0 && (self.end == self.buf.len() || want > self.buf.len() - self.pos) {
                self.buf.copy_within(self.pos..self.end, 0);
                self.end -= self.pos;
                self.pos = 0;
            }
            if self.end == self.buf.len() {
                let grown = self.buf.len() * 2;
                self.buf.resize(grown, 0);
            }
            match self.reader.read(&mut self.buf[self.end..]) {
                Ok(0) => self.eof = true,
                Ok(n) => self.end += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Header,
    Body,
    Trailer,
    Finished,
}

pub struct InflateReader<'a> {
    source: Source<'a>,
    inf: Inflater,
    format: Format,
    phase: Phase,
    members: u64,
    emitted: usize,
    member_size: u64,
    crc: u32,
    adler: u32,
    produced: u64,
    limit: u64,
    // For the `Read` implementation.
    pending: (usize, usize),
}

fn read_failure(error: &io::Error, what: &str) -> CompressFailure {
    inflate_failure(error, what)
}

impl<'a> InflateReader<'a> {
    pub fn new(reader: impl Read + 'a, format: Format, limit: u64) -> InflateReader<'a> {
        let mut inf = Inflater::new();
        inf.reserve_to(OUTPUT_BUFFER);
        InflateReader {
            source: Source {
                reader: Box::new(reader),
                buf: vec![0; INPUT_BUFFER],
                pos: 0,
                end: 0,
                eof: false,
            },
            inf,
            format,
            phase: Phase::Header,
            members: 0,
            emitted: 0,
            member_size: 0,
            crc: 0,
            adler: 1,
            produced: 0,
            limit,
            pending: (0, 0),
        }
    }

    fn what(&self) -> &'static str {
        self.format.name()
    }

    fn fill(&mut self, want: usize) -> Result<(), CompressFailure> {
        let what = self.what();
        self.source
            .fill(want)
            .map_err(|error| read_failure(&error, what))
    }

    /// Reads the frame header for the next stream. Returns false when there is none (the
    /// input ended after at least one gzip member).
    fn read_header(&mut self) -> Result<bool, CompressFailure> {
        let what = self.what();
        self.fill(1)?;
        if self.source.avail().is_empty() {
            if self.members == 0 {
                return Err(failure(
                    "E_COMPRESS_TRUNCATED",
                    match self.format {
                        Format::Raw => {
                            "the deflate data is empty: a deflate stream has at least one block"
                        }
                        Format::Zlib => {
                            "the zlib data is empty: a zlib stream has at least a header"
                        }
                        Format::Gzip => {
                            "the gzip data is empty: a gzip stream has at least a header"
                        }
                    },
                ));
            }
            return Ok(false);
        }
        match self.format {
            Format::Raw => {}
            Format::Zlib => {
                self.fill(2)?;
                match frame::parse_zlib_header(self.source.avail())? {
                    Some(n) => self.source.consume(n),
                    None => return Err(frame::truncated(what)),
                }
            }
            Format::Gzip => {
                if self.members > 0 {
                    self.fill(2)?;
                    let avail = self.source.avail();
                    if avail[0] != 0x1f || (avail.len() > 1 && avail[1] != 0x8b) {
                        return Err(failure(
                            "E_COMPRESS_TRAILING_DATA",
                            format!(
                                "data follows the last gzip member and is not another member (after {} member{})",
                                self.members,
                                if self.members == 1 { "" } else { "s" }
                            ),
                        ));
                    }
                }
                let mut want = 10;
                loop {
                    self.fill(want)?;
                    match frame::parse_gzip_header(self.source.avail())? {
                        Some(n) => {
                            self.source.consume(n);
                            break;
                        }
                        None => {
                            let have = self.source.avail().len();
                            if self.source.eof || have >= frame::MAX_GZIP_HEADER {
                                return Err(frame::truncated(what));
                            }
                            want = have + 1;
                        }
                    }
                }
            }
        }
        Ok(true)
    }

    fn read_trailer(&mut self) -> Result<(), CompressFailure> {
        let what = self.what();
        match self.format {
            Format::Raw => {}
            Format::Zlib => {
                self.fill(4)?;
                let avail = self.source.avail();
                if avail.len() < 4 {
                    return Err(frame::truncated(what));
                }
                let expected = u32::from_be_bytes([avail[0], avail[1], avail[2], avail[3]]);
                self.source.consume(4);
                if expected != self.adler {
                    return Err(frame::corrupt(what, "incorrect data check"));
                }
            }
            Format::Gzip => {
                self.fill(8)?;
                let avail = self.source.avail();
                if avail.len() < 8 {
                    return Err(frame::truncated(what));
                }
                let crc = u32::from_le_bytes([avail[0], avail[1], avail[2], avail[3]]);
                let size = u32::from_le_bytes([avail[4], avail[5], avail[6], avail[7]]);
                self.source.consume(8);
                if crc != self.crc {
                    return Err(frame::corrupt(what, "incorrect data check"));
                }
                if size != self.member_size as u32 {
                    return Err(frame::corrupt(what, "incorrect length check"));
                }
            }
        }
        self.members += 1;
        if self.format != Format::Gzip {
            self.fill(1)?;
            if !self.source.avail().is_empty() {
                return Err(failure(
                    "E_COMPRESS_TRAILING_DATA",
                    format!("data follows the end of the {what} stream"),
                ));
            }
        }
        Ok(())
    }

    /// The next decoded bytes, or `None` once every stream has ended.
    pub fn next_chunk(&mut self) -> Result<Option<&[u8]>, CompressFailure> {
        match self.advance()? {
            Some((from, to)) => Ok(Some(&self.inf.out[from..to])),
            None => Ok(None),
        }
    }

    fn advance(&mut self) -> Result<Option<(usize, usize)>, CompressFailure> {
        let what = self.what();
        loop {
            match self.phase {
                Phase::Finished => return Ok(None),
                Phase::Header => {
                    if !self.read_header()? {
                        self.phase = Phase::Finished;
                        continue;
                    }
                    self.inf.clear_output();
                    self.inf.restart();
                    self.emitted = 0;
                    self.member_size = 0;
                    self.crc = 0;
                    self.adler = 1;
                    self.phase = Phase::Body;
                }
                Phase::Body => {
                    if self.emitted < self.inf.op {
                        let (from, to) = (self.emitted, self.inf.op);
                        let chunk = &self.inf.out[from..to];
                        let size = (to - from) as u64;
                        if self.produced.saturating_add(size) > self.limit {
                            return Err(limit_failure(self.limit));
                        }
                        self.produced += size;
                        self.member_size += size;
                        match self.format {
                            Format::Raw => {}
                            Format::Zlib => self.adler = adler32_update(self.adler, chunk),
                            Format::Gzip => self.crc = crc32_update(self.crc, chunk),
                        }
                        self.emitted = to;
                        return Ok(Some((from, to)));
                    }
                    if self.inf.is_done() {
                        self.phase = Phase::Trailer;
                        continue;
                    }
                    let eof = self.source.eof;
                    let (used, status) =
                        self.inf
                            .decode(self.source.avail(), eof)
                            .map_err(|error| match error {
                                super::inflate::InflateError::Truncated => frame::truncated(what),
                                super::inflate::InflateError::Corrupt(why) => {
                                    frame::corrupt(what, why)
                                }
                            })?;
                    self.source.consume(used);
                    match status {
                        Status::End => {}
                        Status::OutputFull => {
                            // Everything before the window was handed out; make room.
                            if self.emitted == self.inf.op {
                                self.inf.slide();
                                self.emitted = self.inf.op;
                            }
                        }
                        // What has been decoded is handed out before more is waited for.
                        Status::NeedInput if self.emitted < self.inf.op => {}
                        Status::NeedInput => {
                            let want = self.source.avail().len() + 1;
                            self.fill(want)?;
                        }
                    }
                }
                Phase::Trailer => {
                    self.read_trailer()?;
                    self.phase = if self.format == Format::Gzip {
                        Phase::Header
                    } else {
                        Phase::Finished
                    };
                }
            }
        }
    }
}

impl Read for InflateReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() {
            return Ok(0);
        }
        if self.pending.0 == self.pending.1 {
            match self.advance() {
                Ok(Some(range)) => self.pending = range,
                Ok(None) => return Ok(0),
                Err(found) => {
                    return Err(io::Error::other(found));
                }
            }
        }
        let (from, to) = self.pending;
        let n = (to - from).min(buffer.len());
        buffer[..n].copy_from_slice(&self.inf.out[from..from + n]);
        self.pending.0 += n;
        Ok(n)
    }
}
