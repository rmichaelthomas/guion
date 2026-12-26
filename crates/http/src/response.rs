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
    pub fn read_body(mut self, limit: usize) -> Result<Vec<u8>, Error> {
        let framing = self.framing.clone()?;
        let mut connection = self
            .connection
            .take()
            .ok_or_else(|| failed("the body has been read"))?;
        let mut body = Body {
            connection: &mut connection,
            at: 0,
            out: Vec::new(),
            limit,
            control: self.control,
        };
        match framing {
            Framing::Length(length) => {
                if length > limit as u64 {
                    return Err(Error::TooLarge);
                }
                body.out.reserve((length as usize).min(READ));
                body.exactly(length)?;
            }
            Framing::Chunked => body.chunked()?,
            Framing::Close => body.until_closed()?,
        }
        body.compact();
        let out = body.out;
        if framing != Framing::Close && self.reusable && connection.buffer.is_empty() {
            self.pool.keep(&self.key, connection);
        }
        Ok(out)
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

struct Body<'a, 'c> {
    connection: &'a mut Connection,
    /// How much of the connection's buffer has been used. It is dropped from the front once for
    /// each read of the socket, not once for each chunk in what was read.
    at: usize,
    out: Vec<u8>,
    limit: usize,
    control: Control<'c>,
}

impl Body<'_, '_> {
    fn push(&mut self, count: usize) -> Result<(), Error> {
        if count > self.limit - self.out.len() {
            return Err(Error::TooLarge);
        }
        self.out
            .extend_from_slice(&self.connection.buffer[self.at..self.at + count]);
        self.at += count;
        Ok(())
    }

    /// What has been read and not used.
    fn unused(&self) -> &[u8] {
        &self.connection.buffer[self.at..]
    }

    fn compact(&mut self) {
        self.connection.buffer.drain(..self.at);
        self.at = 0;
    }

    /// Reads more into the empty or partial buffer; `false` at the end of the stream.
    fn fill(&mut self) -> Result<bool, Error> {
        self.compact();
        let start = self.connection.buffer.len();
        self.connection.buffer.resize(start + READ, 0);
        let count = read_some(
            &mut self.connection.stream,
            &mut self.connection.buffer[start..],
            self.control,
        );
        self.connection
            .buffer
            .truncate(start + *count.as_ref().unwrap_or(&0));
        Ok(count? > 0)
    }

    fn exactly(&mut self, length: u64) -> Result<(), Error> {
        let mut left = length;
        loop {
            let take = self
                .unused()
                .len()
                .min(left.try_into().unwrap_or(usize::MAX));
            self.push(take)?;
            left -= take as u64;
            if left == 0 {
                return Ok(());
            }
            if !self.fill()? {
                return Err(failed("the server closed the connection inside the body"));
            }
        }
    }

    fn until_closed(&mut self) -> Result<(), Error> {
        loop {
            self.push(self.unused().len())?;
            if !self.fill()? {
                return Ok(());
            }
        }
    }

    /// Takes a line ending in CRLF, without it.
    fn line(&mut self, most: usize) -> Result<Vec<u8>, Error> {
        let mut scanned = 0;
        loop {
            if let Some(found) = self.unused()[scanned..].iter().position(|&b| b == b'\n') {
                let end = scanned + found;
                if end > most || end == 0 || self.unused()[end - 1] != b'\r' {
                    return Err(failed("invalid chunked body"));
                }
                let line = self.unused()[..end - 1].to_vec();
                self.at += end + 1;
                return Ok(line);
            }
            scanned = self.unused().len();
            if scanned > most {
                return Err(failed("invalid chunked body"));
            }
            if !self.fill()? {
                return Err(failed("the server closed the connection inside the body"));
            }
        }
    }

    fn chunked(&mut self) -> Result<(), Error> {
        loop {
            let line = self.line(MAX_CHUNK_LINE)?;
            let digits = line.iter().take_while(|b| b.is_ascii_hexdigit()).count();
            let rest = trim(&line[digits..]);
            if digits == 0 || !(rest.is_empty() || rest[0] == b';') || line.contains(&b'\r') {
                return Err(failed("invalid chunk size"));
            }
            let size = line[..digits]
                .iter()
                .try_fold(0u64, |size, &b| {
                    let digit = (b as char).to_digit(16)?;
                    size.checked_mul(16)?.checked_add(u64::from(digit))
                })
                .ok_or_else(|| failed("chunk size overflow"))?;
            if size == 0 {
                break;
            }
            if size > (self.limit - self.out.len()) as u64 {
                return Err(Error::TooLarge);
            }
            self.exactly(size)?;
            if !self.line(2)?.is_empty() {
                return Err(failed("invalid chunked body"));
            }
        }
        // Trailer fields are read and dropped.
        let mut trailers = 0;
        loop {
            let line = self.line(MAX_TRAILERS)?;
            if line.is_empty() {
                return Ok(());
            }
            trailers += line.len() + 2;
            if trailers > MAX_TRAILERS {
                return Err(failed("the response trailers are too large"));
            }
        }
    }
}
