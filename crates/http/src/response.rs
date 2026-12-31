//! Writing a request, then reading the response head and body.

use crate::connect::{Connection, Pool};
use crate::transport::{would_block, Transport};
use crate::{failed, Control, Error};
use std::io::{ErrorKind, Read, Write};
use std::sync::Arc;

/// The most a response head (interim responses included) may be, and the most header fields one
/// may have.
const MAX_HEAD: usize = 8192 + 4096 * 100;
const MAX_HEADERS: usize = 100;
/// The most a chunk-size line, or the trailer section, may be.
const MAX_CHUNK_LINE: usize = 4096;
const MAX_TRAILERS: usize = 16 * 1024;
const READ: usize = 64 * 1024;

/// Reads once, waiting no longer than the request may.
fn read_some(
    stream: &mut dyn Transport,
    into: &mut [u8],
    control: Control<'_>,
) -> Result<usize, Error> {
    loop {
        control.check()?;
        match stream.read(into) {
            Ok(count) => return Ok(count),
            Err(error) if would_block(&error) => {}
            Err(error) => return Err(failed(format!("cannot read from the server: {error}"))),
        }
    }
}

/// Writes all of `data`.
pub(crate) fn write(
    stream: &mut Box<dyn Transport>,
    data: &[u8],
    control: Control<'_>,
) -> Result<(), Error> {
    write_or_hear(stream, data, None, control).map(|_| ())
}

/// Writes `data`, giving up with `false` when a server that has stopped reading has something to
/// say: it is read into `heard`.
fn write_or_hear(
    stream: &mut Box<dyn Transport>,
    mut data: &[u8],
    mut heard: Option<&mut Vec<u8>>,
    control: Control<'_>,
) -> Result<bool, Error> {
    let lost = |error: std::io::Error| failed(format!("cannot write to the server: {error}"));
    while !data.is_empty() {
        control.check()?;
        match stream.write(&data[..data.len().min(READ)]) {
            Ok(0) => return Err(lost(ErrorKind::WriteZero.into())),
            Ok(count) => data = &data[count..],
            Err(error) if would_block(&error) => {
                if let Some(heard) = heard.as_deref_mut() {
                    let mut chunk = [0; 4096];
                    match stream.read(&mut chunk) {
                        Ok(count) if count > 0 => {
                            heard.extend_from_slice(&chunk[..count]);
                            return Ok(false);
                        }
                        _ => {}
                    }
                }
            }
            Err(error) => return Err(lost(error)),
        }
    }
    loop {
        control.check()?;
        match stream.flush() {
            Ok(()) => return Ok(true),
            Err(error) if would_block(&error) => {}
            Err(error) => return Err(lost(error)),
        }
    }
}

pub(crate) struct Head {
    status: u16,
    /// 0 or 1, for HTTP/1.0 or HTTP/1.1.
    minor: u8,
    headers: Vec<(String, Vec<u8>)>,
    /// Whether the whole request was sent.
    sent: bool,
}

/// Sends a request and reads the head that answers it.
pub(crate) fn exchange(
    connection: &mut Connection,
    head: &[u8],
    body: &[u8],
    control: Control<'_>,
) -> Result<Head, Error> {
    connection.buffer.clear();
    let mut heard = Vec::new();
    // A small body goes in the same packet as the head.
    let written = if body.len() <= READ {
        let mut whole = Vec::with_capacity(head.len() + body.len());
        whole.extend_from_slice(head);
        whole.extend_from_slice(body);
        write_or_hear(&mut connection.stream, &whole, Some(&mut heard), control)
    } else {
        write_or_hear(&mut connection.stream, head, Some(&mut heard), control).and_then(|sent| {
            Ok(sent && write_or_hear(&mut connection.stream, body, Some(&mut heard), control)?)
        })
    };
    connection.buffer = heard;
    connection.received = !connection.buffer.is_empty();
    let (sent, write_error) = match written {
        Ok(sent) => (sent, None),
        // A server may answer and close before the request is all sent.
        Err(error @ Error::Failed(_)) => (false, Some(error)),
        Err(error) => return Err(error),
    };
    match read_head(connection, control) {
        Ok(mut parsed) => {
            parsed.sent = sent;
            Ok(parsed)
        }
        Err(error @ (Error::Timeout | Error::Cancelled)) => Err(error),
        Err(error) => Err(write_error.unwrap_or(error)),
    }
}

/// Where the head at the start of `bytes` ends: after the first empty line. Lines may end in CRLF
/// or in LF alone.
pub(crate) fn head_end(bytes: &[u8], from: usize) -> Option<usize> {
    let mut at = from;
    while let Some(found) = bytes.get(at..)?.iter().position(|&b| b == b'\n') {
        let next = at + found + 1;
        match bytes.get(next) {
            Some(b'\n') => return Some(next + 1),
            Some(b'\r') if bytes.get(next + 1) == Some(&b'\n') => return Some(next + 2),
            _ => at = next,
        }
    }
    None
}

fn read_head(connection: &mut Connection, control: Control<'_>) -> Result<Head, Error> {
    let mut total = 0;
    loop {
        let mut scanned: usize = 0;
        let end = loop {
            // Empty lines before a status line are read past (RFC 9112 section 2.2).
            let blank = connection
                .buffer
                .iter()
                .take_while(|&&b| b == b'\r' || b == b'\n')
                .count();
            total += blank;
            connection.buffer.drain(..blank);
            scanned = scanned.saturating_sub(blank);
            if let Some(end) = head_end(&connection.buffer, scanned) {
                break end;
            }
            // The last three bytes may begin the empty line.
            scanned = connection.buffer.len().saturating_sub(3);
            if total + connection.buffer.len() > MAX_HEAD {
                return Err(failed("the response head is too large"));
            }
            let start = connection.buffer.len();
            connection.buffer.resize(start + 8192, 0);
            let count = read_some(
                &mut connection.stream,
                &mut connection.buffer[start..],
                control,
            );
            connection
                .buffer
                .truncate(start + *count.as_ref().unwrap_or(&0));
            if count? == 0 {
                return Err(failed(
                    "the server closed the connection without a response",
                ));
            }
            connection.received = true;
        };
        total += end;
        if total > MAX_HEAD {
            return Err(failed("the response head is too large"));
        }
        let head = parse_head(&connection.buffer[..end])?;
        connection.buffer.drain(..end);
        // Interim responses are read past; 101 ends HTTP on this connection, so it is final.
        if !(100..200).contains(&head.status) || head.status == 101 {
            return Ok(head);
        }
    }
}

fn parse_head(bytes: &[u8]) -> Result<Head, Error> {
    let mut lines = bytes
        .split(|&b| b == b'\n')
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line));
    let invalid = || failed("invalid HTTP response");
    let status_line = lines.next().ok_or_else(invalid)?;
    let (minor, rest) = if let Some(rest) = status_line.strip_prefix(b"HTTP/1.1 ") {
        (1, rest)
    } else if let Some(rest) = status_line.strip_prefix(b"HTTP/1.0 ") {
        (0, rest)
    } else {
        return Err(invalid());
    };
    let code = rest.get(..3).ok_or_else(invalid)?;
    if !code.iter().all(u8::is_ascii_digit)
        || code[0] == b'0'
        || !matches!(rest.get(3), None | Some(b' '))
        || rest.contains(&b'\r')
        || rest.contains(&0)
    {
        return Err(invalid());
    }
    let status = code.iter().fold(0, |n, &b| n * 10 + u16::from(b - b'0'));
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            break;
        }
        if headers.len() == MAX_HEADERS {
            return Err(failed("the response has too many headers"));
        }
        let colon = line.iter().position(|&b| b == b':').ok_or_else(invalid)?;
        let (name, value) = (&line[..colon], &line[colon + 1..]);
        // A folded line, or space before the colon, is not a header name.
        let name = std::str::from_utf8(name)
            .ok()
            .filter(|name| crate::is_token(name))
            .ok_or_else(invalid)?;
        if value.iter().any(|&b| (b < 0x20 && b != b'\t') || b == 0x7f) {
            return Err(invalid());
        }
        headers.push((name.to_ascii_lowercase(), trim(value).to_vec()));
    }
    Ok(Head {
        status,
        minor,
        headers,
        sent: true,
    })
}

fn trim(mut value: &[u8]) -> &[u8] {
    while let [b' ' | b'\t', rest @ ..] = value {
        value = rest;
    }
    while let [rest @ .., b' ' | b'\t'] = value {
        value = rest;
    }
    value
}

/// How the body's end is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Framing {
    Length(u64),
    Chunked,
    Close,
}

fn framing(head: &Head, to_head_request: bool) -> Result<Framing, Error> {
    let values = |name: &'static str| {
        head.headers
            .iter()
            .filter(move |(have, _)| have == name)
            .map(|(_, value)| value.as_slice())
    };
    let mut length = None;
    for value in values("content-length") {
        let parsed = std::str::from_utf8(value)
            .ok()
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or_else(|| failed("invalid Content-Length"))?;
        if length.replace(parsed).is_some_and(|other| other != parsed) {
            return Err(failed("conflicting Content-Length headers"));
        }
    }
    if to_head_request || matches!(head.status, 100..=199 | 204 | 304) {
        return Ok(Framing::Length(0));
    }
    let mut codings = values("transfer-encoding").peekable();
    if codings.peek().is_some() {
        // Either of these leaves two readings of where the response ends.
        if length.is_some() {
            return Err(failed("both Content-Length and Transfer-Encoding"));
        }
        if head.minor == 0 {
            return Err(failed("Transfer-Encoding in an HTTP/1.0 response"));
        }
        let only = codings.next().unwrap_or_default();
        if codings.next().is_some() || !only.eq_ignore_ascii_case(b"chunked") {
            return Err(failed("unsupported Transfer-Encoding"));
        }
        return Ok(Framing::Chunked);
    }
    Ok(length.map_or(Framing::Close, Framing::Length))
}

/// A response whose head has been read.
pub struct Response<'c> {
    status: u16,
    headers: Vec<(String, Vec<u8>)>,
    framing: Result<Framing, Error>,
    reusable: bool,
    connection: Option<Connection>,
    pool: Arc<Pool>,
    key: String,
    control: Control<'c>,
}

impl std::fmt::Debug for Response<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Response")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl<'c> Response<'c> {
    pub(crate) fn new(
        head: Head,
        to_head_request: bool,
        connection: Connection,
        pool: Arc<Pool>,
        key: String,
        control: Control<'c>,
    ) -> Response<'c> {
        let says = |word: &[u8]| {
            head.headers
                .iter()
                .filter(|(name, _)| name == "connection")
                .flat_map(|(_, value)| value.split(|&b| b == b','))
                .any(|token| trim(token).eq_ignore_ascii_case(word))
        };
        let kept = if head.minor == 1 {
            !says(b"close")
        } else {
            says(b"keep-alive")
        };
        let framing = framing(&head, to_head_request);
        let reusable = head.sent && kept && head.status != 101;
        Response {
            status: head.status,
            headers: head.headers,
            framing,
            reusable,
            connection: Some(connection),
            pool,
            key,
            control,
        }
    }

    pub fn status(&self) -> u16 {
        self.status
    }

    /// The header fields in the order sent, names in lowercase, values as bytes.
    pub fn headers(&self) -> &[(String, Vec<u8>)] {
        &self.headers
    }

    pub fn header(&self, name: &str) -> Option<&[u8]> {
        self.headers
            .iter()
            .find(|(have, _)| have == name)
            .map(|(_, value)| value.as_slice())
    }

    /// The body's length, when the head gives it.
    pub fn content_length(&self) -> Option<u64> {
        match self.framing {
            Ok(Framing::Length(length)) => Some(length),
            _ => None,
        }
    }

    /// Why the head's framing headers are refused, when they are. `read_body` fails with it.
    pub fn framing_error(&self) -> Option<&Error> {
        self.framing.as_ref().err()
    }

    /// Reads the whole body, at most `limit` bytes of it.
    pub fn read_body(self, limit: usize) -> Result<Vec<u8>, Error> {
        let control = self.control;
        let mut body = self.into_body(limit as u64)?;
        let mut out = Vec::new();
        if let Stage::Length(length) = body.stage {
            out.reserve((length as usize).min(READ));
        }
        while body.read(&mut out, usize::MAX, control)? > 0 {}
        Ok(out)
    }

    /// The body, to be read as it arrives: at most `limit` bytes in all. A body whose length the
    /// head gives is refused here when it is longer.
    pub fn into_body(mut self, limit: u64) -> Result<Body, Error> {
        let framing = self.framing.clone()?;
        let stage = match framing {
            Framing::Length(length) if length > limit => return Err(Error::TooLarge),
            Framing::Length(length) => Stage::Length(length),
            Framing::Chunked => Stage::Size,
            Framing::Close => Stage::Close,
        };
        let connection = self
            .connection
            .take()
            .ok_or_else(|| failed("the body has been read"))?;
        let mut body = Body {
            connection: Some(connection),
            at: 0,
            stage,
            left: limit,
            reusable: self.reusable && framing != Framing::Close,
            pool: Arc::clone(&self.pool),
            key: std::mem::take(&mut self.key),
        };
        if framing == Framing::Length(0) {
            body.finish();
        }
        Ok(body)
    }
}

impl Drop for Response<'_> {
    /// A connection whose whole answer has already arrived is kept although nobody read the body.
    fn drop(&mut self) {
        let Some(mut connection) = self.connection.take() else {
            return;
        };
        if let Ok(Framing::Length(length)) = self.framing {
            if self.reusable && connection.buffer.len() as u64 == length {
                connection.buffer.clear();
                self.pool.keep(&self.key, connection);
            }
        }
    }
}

/// Where in the body the next byte is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    /// In a body of known length, with this much to come.
    Length(u64),
    /// In a body that ends when the connection does.
    Close,
    /// Before a chunk's size line.
    Size,
    /// In a chunk, with this much to come.
    Chunk(u64),
    /// Before the line end that follows a chunk.
    ChunkEnd,
    /// In the trailer section, after this many bytes of it.
    Trailers(usize),
    Done,
}

/// What stopped the reading of bytes already received.
enum Paused {
    /// They are used up.
    Empty,
    /// The caller has as many as it asked for.
    Full,
    Done,
}

/// A response body read as it arrives. Dropping it before its end closes the connection; at its end
/// the connection is kept for the next request, as after [`Response::read_body`].
pub struct Body {
    connection: Option<Connection>,
    /// How much of the connection's buffer has been used. It is dropped from the front once for
    /// each read of the socket, not once for each chunk in what was read.
    at: usize,
    stage: Stage,
    /// How much more the body may hold.
    left: u64,
    reusable: bool,
    pool: Arc<Pool>,
    key: String,
}

impl std::fmt::Debug for Body {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Body")
            .field("stage", &self.stage)
            .finish_non_exhaustive()
    }
}

impl Body {
    /// Whether the whole body has been read.
    pub fn is_done(&self) -> bool {
        self.stage == Stage::Done
    }

    /// Appends the next bytes of the body to `out`, `most` (at least 1) or fewer, and says how
    /// many: as soon as there is one, or 0 at the end. After [`Error::Timeout`] nothing is lost and
    /// the read can be made again; any other error is the end of the body.
    pub fn read(
        &mut self,
        out: &mut Vec<u8>,
        most: usize,
        control: Control<'_>,
    ) -> Result<usize, Error> {
        let start = out.len();
        let enough = start.saturating_add(most.max(1));
        loop {
            let paused = self.take(out, enough);
            let count = out.len() - start;
            match paused {
                // The error is met again by the next read, after what came before it.
                Err(_) if count > 0 => return Ok(count),
                Err(error) => return Err(error),
                Ok(Paused::Done) => {
                    self.finish();
                    return Ok(count);
                }
                Ok(_) if count > 0 => return Ok(count),
                Ok(_) => {}
            }
            if !self.fill(control)? {
                if self.stage != Stage::Close {
                    return Err(failed("the server closed the connection inside the body"));
                }
                self.finish();
                return Ok(0);
            }
        }
    }

    /// The body is whole: the connection goes back to the pool if it can be used again.
    fn finish(&mut self) {
        self.stage = Stage::Done;
        let Some(mut connection) = self.connection.take() else {
            return;
        };
        connection.buffer.drain(..self.at);
        self.at = 0;
        if self.reusable && connection.buffer.is_empty() {
            self.pool.keep(&self.key, connection);
        }
    }

    /// What has been received and not used.
    fn unused(&self) -> &[u8] {
        self.connection
            .as_ref()
            .map_or(&[], |connection| &connection.buffer[self.at..])
    }

    /// Receives more; `false` at the end of the connection.
    fn fill(&mut self, control: Control<'_>) -> Result<bool, Error> {
        let Some(connection) = self.connection.as_mut() else {
            return Err(failed("the body has been read"));
        };
        connection.buffer.drain(..self.at);
        self.at = 0;
        let start = connection.buffer.len();
        connection.buffer.resize(start + READ, 0);
        let count = read_some(
            &mut connection.stream,
            &mut connection.buffer[start..],
            control,
        );
        connection
            .buffer
            .truncate(start + *count.as_ref().unwrap_or(&0));
        Ok(count? > 0)
    }

    /// Moves body bytes from what has been received to `out`, until `out` holds `enough`.
    fn take(&mut self, out: &mut Vec<u8>, enough: usize) -> Result<Paused, Error> {
        loop {
            match self.stage {
                Stage::Done | Stage::Length(0) => return Ok(Paused::Done),
                Stage::Chunk(0) => self.stage = Stage::ChunkEnd,
                Stage::Length(length) | Stage::Chunk(length) => {
                    let ready = self
                        .unused()
                        .len()
                        .min(length.try_into().unwrap_or(usize::MAX));
                    if ready == 0 {
                        return Ok(Paused::Empty);
                    }
                    let count = ready.min(enough - out.len());
                    if count == 0 {
                        return Ok(Paused::Full);
                    }
                    self.push(out, count);
                    let length = length - count as u64;
                    self.stage = match self.stage {
                        Stage::Length(_) => Stage::Length(length),
                        _ => Stage::Chunk(length),
                    };
                }
                Stage::Close => {
                    let ready = self.unused().len();
                    if ready == 0 {
                        return Ok(Paused::Empty);
                    }
                    if self.left == 0 {
                        return Err(Error::TooLarge);
                    }
                    let count = ready
                        .min(self.left.try_into().unwrap_or(usize::MAX))
                        .min(enough - out.len());
                    if count == 0 {
                        return Ok(Paused::Full);
                    }
                    self.push(out, count);
                }
                Stage::Size => {
                    let Some(line) = self.line(MAX_CHUNK_LINE)? else {
                        return Ok(Paused::Empty);
                    };
                    let (size, length) = (chunk_size(line)?, line.len() + 2);
                    if size > self.left {
                        return Err(Error::TooLarge);
                    }
                    self.at += length;
                    self.stage = match size {
                        0 => Stage::Trailers(0),
                        size => Stage::Chunk(size),
                    };
                }
                Stage::ChunkEnd => {
                    let Some(line) = self.line(2)? else {
                        return Ok(Paused::Empty);
                    };
                    if !line.is_empty() {
                        return Err(failed("invalid chunked body"));
                    }
                    self.at += 2;
                    self.stage = Stage::Size;
                }
                // Trailer fields are read and dropped.
                Stage::Trailers(before) => {
                    let Some(line) = self.line(MAX_TRAILERS)? else {
                        return Ok(Paused::Empty);
                    };
                    let length = line.len() + 2;
                    if length == 2 {
                        self.at += 2;
                        self.stage = Stage::Done;
                    } else if before + length > MAX_TRAILERS {
                        return Err(failed("the response trailers are too large"));
                    } else {
                        self.at += length;
                        self.stage = Stage::Trailers(before + length);
                    }
                }
            }
        }
    }

    fn push(&mut self, out: &mut Vec<u8>, count: usize) {
        out.extend_from_slice(&self.unused()[..count]);
        self.at += count;
        self.left -= count as u64;
    }

    /// The next line, which ends in CRLF, without it and not yet used; `None` when it has not all
    /// arrived.
    fn line(&self, most: usize) -> Result<Option<&[u8]>, Error> {
        let unused = self.unused();
        match unused.iter().position(|&b| b == b'\n') {
            Some(end) if end > most || end == 0 || unused[end - 1] != b'\r' => {
                Err(failed("invalid chunked body"))
            }
            Some(end) => Ok(Some(&unused[..end - 1])),
            None if unused.len() > most => Err(failed("invalid chunked body")),
            None => Ok(None),
        }
    }
}

fn chunk_size(line: &[u8]) -> Result<u64, Error> {
    let digits = line.iter().take_while(|b| b.is_ascii_hexdigit()).count();
    let rest = trim(&line[digits..]);
    if digits == 0 || !(rest.is_empty() || rest[0] == b';') || line.contains(&b'\r') {
        return Err(failed("invalid chunk size"));
    }
    line[..digits]
        .iter()
        .try_fold(0u64, |size, &b| {
            let digit = (b as char).to_digit(16)?;
            size.checked_mul(16)?.checked_add(u64::from(digit))
        })
        .ok_or_else(|| failed("chunk size overflow"))
}
