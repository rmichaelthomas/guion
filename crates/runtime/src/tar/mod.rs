//! Our own tar (POSIX.1-1988 ustar, POSIX.1-2001 pax and the GNU long-name extensions), read and
//! written with no outside crate.
//!
//! The reader walks an archive entry by entry over any `Read`: it checks each header's checksum,
//! reads octal and base-256 numbers, joins the ustar prefix, applies pax extended headers (path,
//! linkpath, size, mtime with fractions, local and global) and GNU `L` and `K` long names, and
//! hands out each entry's data through `Read`. The writer emits ustar headers, and a pax extended
//! header when a name, a link, a size or a time does not fit ustar.

use std::io::{self, Read, Write};

const BLOCK: usize = 512;
/// A pax or GNU long-name record bigger than this is refused rather than held in memory.
const MAX_METADATA: u64 = 1 << 20;
/// The largest value an 11-digit octal header field holds (8 GiB less one).
const MAX_FIELD: i64 = 0o77_777_777_777;

fn corrupt(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
    Hardlink,
    Other(u8),
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: Vec<u8>,
    pub link: Option<Vec<u8>>,
    pub kind: Kind,
    pub size: u64,
    #[cfg_attr(not(unix), allow(dead_code))]
    pub mode: u32,
    /// Seconds since the Unix epoch and the fraction in nanoseconds.
    #[allow(dead_code)]
    pub mtime: (i64, u32),
}

/// Parses a header number: octal text, or base-256 when the top bit of the first byte is set.
fn number(field: &[u8]) -> io::Result<u64> {
    if field.first().is_some_and(|byte| byte & 0x80 != 0) {
        if field[0] == 0xff {
            return Err(corrupt("a header number is negative"));
        }
        let mut value = u64::from(field[0] & 0x7f);
        for byte in &field[1..] {
            value = value
                .checked_mul(256)
                .and_then(|v| v.checked_add(u64::from(*byte)))
                .ok_or_else(|| corrupt("a header number is too large"))?;
        }
        return Ok(value);
    }
    let mut value = 0u64;
    let mut seen = false;
    for byte in field {
        match byte {
            b'0'..=b'7' => {
                seen = true;
                value = value
                    .checked_mul(8)
                    .and_then(|v| v.checked_add(u64::from(byte - b'0')))
                    .ok_or_else(|| corrupt("a header number is too large"))?;
            }
            b' ' | 0 if !seen => {}
            b' ' | 0 => break,
            _ => return Err(corrupt("a header number is not octal")),
        }
    }
    Ok(value)
}

fn signed_number(field: &[u8]) -> io::Result<i64> {
    if field.first() == Some(&0xff) {
        let mut value = -1i64;
        for byte in &field[1..] {
            value = value
                .checked_mul(256)
                .and_then(|v| v.checked_add(i64::from(*byte)))
                .ok_or_else(|| corrupt("a header time is out of range"))?;
        }
        // Two's complement over the whole field, sign-extended from the low bytes.
        let mut bits = 0i64;
        for byte in &field[1..] {
            bits = bits.wrapping_mul(256).wrapping_add(i64::from(*byte));
        }
        let width = (field.len() - 1) * 8;
        if width >= 64 {
            return Ok(bits);
        }
        return Ok(bits - (1i64 << width));
    }
    i64::try_from(number(field)?).map_err(|_| corrupt("a header time is out of range"))
}

fn text_field(field: &[u8]) -> &[u8] {
    let end = field
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(field.len());
    &field[..end]
}

fn checksum_ok(block: &[u8; BLOCK]) -> io::Result<bool> {
    let stored = number(&block[148..156])?;
    let mut unsigned = 0u64;
    let mut signed = 0i64;
    for (index, byte) in block.iter().enumerate() {
        let byte = if (148..156).contains(&index) {
            b' '
        } else {
            *byte
        };
        unsigned += u64::from(byte);
        signed += i64::from(byte as i8);
    }
    Ok(stored == unsigned || i64::try_from(stored).ok() == Some(signed))
}

#[derive(Default, Clone)]
struct Pax {
    path: Option<Vec<u8>>,
    link: Option<Vec<u8>>,
    size: Option<u64>,
    mtime: Option<(i64, u32)>,
    mode: Option<u32>,
}

fn parse_time(text: &str) -> io::Result<(i64, u32)> {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, fraction),
        None => (text, ""),
    };
    let negative = whole.starts_with('-');
    let secs: i64 = whole
        .parse()
        .map_err(|_| corrupt("a pax mtime is not a number"))?;
    let mut digits: String = fraction.chars().take(9).collect();
    if !digits.chars().all(|c| c.is_ascii_digit()) {
        return Err(corrupt("a pax mtime is not a number"));
    }
    while digits.len() < 9 {
        digits.push('0');
    }
    let nanos: u32 = digits.parse().unwrap_or(0);
    if negative && nanos > 0 {
        // -1.5 is -2 seconds and 0.5 forward.
        return Ok((secs - 1, 1_000_000_000 - nanos));
    }
    Ok((secs, nanos))
}

fn parse_pax(data: &[u8], into: &mut Pax) -> io::Result<()> {
    let mut rest = data;
    while !rest.is_empty() {
        let space = rest
            .iter()
            .position(|byte| *byte == b' ')
            .ok_or_else(|| corrupt("a pax record has no length"))?;
        let length: usize = std::str::from_utf8(&rest[..space])
            .ok()
            .and_then(|text| text.parse().ok())
            .ok_or_else(|| corrupt("a pax record length is not a number"))?;
        if length <= space + 1 || length > rest.len() || rest[length - 1] != b'\n' {
            return Err(corrupt("a pax record has the wrong length"));
        }
        let body = &rest[space + 1..length - 1];
        rest = &rest[length..];
        let Some(equals) = body.iter().position(|byte| *byte == b'=') else {
            return Err(corrupt("a pax record has no `=`"));
        };
        let (key, value) = (&body[..equals], &body[equals + 1..]);
        let text =
            || std::str::from_utf8(value).map_err(|_| corrupt("a pax value is not valid UTF-8"));
        match key {
            b"path" => into.path = Some(value.to_vec()),
            b"linkpath" => into.link = Some(value.to_vec()),
            b"size" => {
                into.size = Some(
                    text()?
                        .parse()
                        .map_err(|_| corrupt("a pax size is not a number"))?,
                )
            }
            b"mtime" => into.mtime = Some(parse_time(text()?)?),
            b"mode" => {
                into.mode = u32::from_str_radix(text()?, 8).ok();
            }
            _ => {}
        }
    }
    Ok(())
}

/// Reads entries from a tar stream. After `next` returns an entry, `Read` gives its data.
pub struct Reader<R: Read> {
    inner: R,
    /// Data bytes of the current entry not yet read.
    remaining: u64,
    /// Padding after the current entry's data.
    padding: u64,
    finished: bool,
    global: Pax,
}

impl<R: Read> Reader<R> {
    pub fn new(inner: R) -> Self {
        Reader {
            inner,
            remaining: 0,
            padding: 0,
            finished: false,
            global: Pax::default(),
        }
    }

    fn read_full(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut filled = 0;
        while filled < buf.len() {
            match self.inner.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(filled)
    }

    fn discard(&mut self, mut count: u64) -> io::Result<()> {
        let mut scratch = [0u8; 8192];
        while count > 0 {
            let want = count.min(scratch.len() as u64) as usize;
            let got = self.read_full(&mut scratch[..want])?;
            if got < want {
                return Err(corrupt("the archive ends inside an entry"));
            }
            count -= got as u64;
        }
        Ok(())
    }

    fn read_block(&mut self) -> io::Result<Option<[u8; BLOCK]>> {
        let mut block = [0u8; BLOCK];
        let got = self.read_full(&mut block)?;
        if got == 0 {
            return Ok(None);
        }
        if got < BLOCK {
            return Err(corrupt("the archive ends inside a header"));
        }
        Ok(Some(block))
    }

    fn metadata(&mut self, size: u64) -> io::Result<Vec<u8>> {
        if size > MAX_METADATA {
            return Err(corrupt("an extended header is too large"));
        }
        let mut data = vec![0u8; size as usize];
        if self.read_full(&mut data)? < data.len() {
            return Err(corrupt("the archive ends inside an extended header"));
        }
        self.discard((BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64)?;
        Ok(data)
    }

    /// The next entry, or `None` at the end-of-archive marker (or a clean end of input).
    pub fn next(&mut self) -> io::Result<Option<Entry>> {
        if self.finished {
            return Ok(None);
        }
        self.discard(self.remaining + self.padding)?;
        self.remaining = 0;
        self.padding = 0;
        let mut long_name: Option<Vec<u8>> = None;
        let mut long_link: Option<Vec<u8>> = None;
        let mut local = Pax::default();
        loop {
            let Some(block) = self.read_block()? else {
                self.finished = true;
                return Ok(None);
            };
            if block.iter().all(|byte| *byte == 0) {
                self.finished = true;
                return Ok(None);
            }
            if !checksum_ok(&block)? {
                return Err(corrupt("a header checksum does not match"));
            }
            let flag = block[156];
            let size = number(&block[124..136])?;
            match flag {
                b'x' => {
                    let data = self.metadata(size)?;
                    parse_pax(&data, &mut local)?;
                    continue;
                }
                b'g' => {
                    let data = self.metadata(size)?;
                    let mut global = self.global.clone();
                    parse_pax(&data, &mut global)?;
                    self.global = global;
                    continue;
                }
                b'L' | b'K' => {
                    let mut data = self.metadata(size)?;
                    while data.last() == Some(&0) {
                        data.pop();
                    }
                    if flag == b'L' {
                        long_name = Some(data);
                    } else {
                        long_link = Some(data);
                    }
                    continue;
                }
                _ => {}
            }
            let ustar = &block[257..263] == b"ustar\0";
            let mut path = text_field(&block[0..100]).to_vec();
            if ustar {
                let prefix = text_field(&block[345..500]);
                if !prefix.is_empty() {
                    let mut joined = prefix.to_vec();
                    joined.push(b'/');
                    joined.extend_from_slice(&path);
                    path = joined;
                }
            }
            let mut link = text_field(&block[157..257]).to_vec();
            if let Some(name) = long_name.take() {
                path = name;
            }
            if let Some(target) = long_link.take() {
                link = target;
            }
            let mut mtime = (signed_number(&block[136..148])?, 0u32);
            let mut mode = (number(&block[100..108])? & 0o7777) as u32;
            let mut size = size;
            for source in [&self.global, &local] {
                if let Some(value) = &source.path {
                    path = value.clone();
                }
                if let Some(value) = &source.link {
                    link = value.clone();
                }
                if let Some(value) = source.size {
                    size = value;
                }
                if let Some(value) = source.mtime {
                    mtime = value;
                }
                if let Some(value) = source.mode {
                    mode = value & 0o7777;
                }
            }
            let kind = match flag {
                0 | b'0' | b'7' => {
                    if path.last() == Some(&b'/') {
                        Kind::Directory
                    } else {
                        Kind::File
                    }
                }
                b'1' => Kind::Hardlink,
                b'2' => Kind::Symlink,
                b'5' => Kind::Directory,
                other => Kind::Other(other),
            };
            self.remaining = size;
            self.padding = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
            return Ok(Some(Entry {
                path,
                link: if matches!(kind, Kind::Symlink | Kind::Hardlink) {
                    Some(link)
                } else {
                    None
                },
                kind,
                size,
                mode,
                mtime,
            }));
        }
    }
}

impl<R: Read> Read for Reader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = (buf.len() as u64).min(self.remaining) as usize;
        let got = self.inner.read(&mut buf[..want])?;
        self.remaining -= got as u64;
        Ok(got)
    }
}

// ---------------------------------------------------------------------------------------------
// writing

pub struct Writer<W: Write> {
    inner: W,
}

fn put_octal(field: &mut [u8], value: u64) -> bool {
    let digits = field.len() - 1;
    let text = format!("{value:0digits$o}");
    if text.len() > digits {
        return false;
    }
    field[..digits].copy_from_slice(text.as_bytes());
    field[digits] = 0;
    true
}

fn pax_record(key: &str, value: &[u8]) -> Vec<u8> {
    // The length counts its own digits.
    let body = key.len() + value.len() + 3;
    let mut length = body;
    loop {
        let total = body + length.to_string().len();
        if total == length {
            break;
        }
        length = total;
    }
    let mut record = format!("{length} {key}=").into_bytes();
    record.extend_from_slice(value);
    record.push(b'\n');
    record
}

/// Splits a path into a ustar prefix and name when it fits in 155 + 100 bytes at a slash.
fn split_path(path: &[u8]) -> Option<(&[u8], &[u8])> {
    if path.len() <= 100 {
        return Some((&[], path));
    }
    let trimmed_len = if path.last() == Some(&b'/') {
        path.len() - 1
    } else {
        path.len()
    };
    for (index, byte) in path[..trimmed_len].iter().enumerate().rev() {
        if *byte == b'/' && index <= 155 && path.len() - index - 1 <= 100 && index > 0 {
            return Some((&path[..index], &path[index + 1..]));
        }
    }
    None
}

impl<W: Write> Writer<W> {
    pub fn new(inner: W) -> Self {
        Writer { inner }
    }

    #[allow(clippy::too_many_arguments)]
    fn header(
        &mut self,
        path: &[u8],
        name_prefix: Option<(&[u8], &[u8])>,
        flag: u8,
        mode: u32,
        size: u64,
        mtime: i64,
        link: &[u8],
    ) -> io::Result<bool> {
        let mut block = [0u8; BLOCK];
        let (prefix, name) = name_prefix.unwrap_or((&[], &path[..path.len().min(100)]));
        block[..name.len()].copy_from_slice(name);
        let mut fits = put_octal(&mut block[100..108], u64::from(mode & 0o7777));
        fits &= put_octal(&mut block[108..116], 0);
        fits &= put_octal(&mut block[116..124], 0);
        fits &= put_octal(&mut block[124..136], size);
        fits &= mtime >= 0 && put_octal(&mut block[136..148], mtime as u64);
        block[156] = flag;
        let link_len = link.len().min(100);
        block[157..157 + link_len].copy_from_slice(&link[..link_len]);
        block[257..263].copy_from_slice(b"ustar\0");
        block[263..265].copy_from_slice(b"00");
        block[345..345 + prefix.len()].copy_from_slice(prefix);
        block[148..156].fill(b' ');
        let sum: u64 = block.iter().map(|byte| u64::from(*byte)).sum();
        let text = format!("{sum:06o}\0 ");
        block[148..156].copy_from_slice(text.as_bytes());
        self.inner.write_all(&block)?;
        Ok(fits)
    }

    fn pax(&mut self, records: &[u8]) -> io::Result<()> {
        self.header(
            b"PaxHeader",
            None,
            b'x',
            0o644,
            records.len() as u64,
            0,
            &[],
        )?;
        self.inner.write_all(records)?;
        let pad = (BLOCK - records.len() % BLOCK) % BLOCK;
        self.inner.write_all(&vec![0u8; pad])
    }

    /// Writes one entry: a header (with a pax extended header first when the name, link, size or
    /// time need one) and `size` bytes of data read from `data`. Directories pass `Kind::Directory`
    /// and no data.
    #[allow(clippy::too_many_arguments)]
    pub fn append(
        &mut self,
        path: &[u8],
        kind: Kind,
        mode: u32,
        mtime: (i64, u32),
        size: u64,
        link: &[u8],
        data: &mut dyn Read,
    ) -> io::Result<()> {
        let flag = match kind {
            Kind::File => b'0',
            Kind::Directory => b'5',
            Kind::Symlink => b'2',
            Kind::Hardlink => b'1',
            Kind::Other(flag) => flag,
        };
        let mut records = Vec::new();
        let split = split_path(path);
        if split.is_none() || path.contains(&0) {
            records.extend(pax_record("path", path));
        }
        if link.len() > 100 {
            records.extend(pax_record("linkpath", link));
        }
        if size > MAX_FIELD as u64 {
            records.extend(pax_record("size", size.to_string().as_bytes()));
        }
        if mtime.0 < 0 || mtime.0 > MAX_FIELD || mtime.1 != 0 {
            let text = if mtime.1 == 0 {
                mtime.0.to_string()
            } else if mtime.0 < 0 {
                // -5 seconds and 0.25 forward is -4.75.
                format!("-{}.{:09}", -(mtime.0 + 1), 1_000_000_000 - mtime.1)
            } else {
                format!("{}.{:09}", mtime.0, mtime.1)
            };
            let text = if text.contains('.') {
                text.trim_end_matches('0').to_owned()
            } else {
                text
            };
            records.extend(pax_record("mtime", text.as_bytes()));
        }
        if !records.is_empty() {
            self.pax(&records)?;
        }
        let header_size = if size > MAX_FIELD as u64 { 0 } else { size };
        let header_time = if mtime.0 < 0 || mtime.0 > MAX_FIELD {
            0
        } else {
            mtime.0
        };
        let fallback;
        let name_prefix = match split {
            Some(parts) => Some(parts),
            None => {
                fallback = path.iter().copied().take(100).collect::<Vec<u8>>();
                Some((&[][..], &fallback[..]))
            }
        };
        self.header(
            path,
            name_prefix,
            flag,
            mode,
            header_size,
            header_time,
            link,
        )?;
        if size > 0 {
            let copied = io::copy(&mut data.take(size), &mut self.inner)?;
            if copied < size {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the data ended before its recorded size",
                ));
            }
            let pad = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
            self.inner.write_all(&vec![0u8; pad as usize])?;
        }
        Ok(())
    }

    /// Writes the end-of-archive marker and returns the writer.
    pub fn finish(mut self) -> io::Result<W> {
        self.inner.write_all(&[0u8; BLOCK * 2])?;
        Ok(self.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(path: &str, size: usize, mtime: (i64, u32)) {
        let data: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
        let mut writer = Writer::new(Vec::new());
        writer
            .append(
                path.as_bytes(),
                Kind::File,
                0o644,
                mtime,
                size as u64,
                &[],
                &mut &data[..],
            )
            .unwrap();
        writer
            .append(
                b"d/",
                Kind::Directory,
                0o755,
                (5, 0),
                0,
                &[],
                &mut io::empty(),
            )
            .unwrap();
        let bytes = writer.finish().unwrap();
        assert_eq!(bytes.len() % 512, 0);
        let mut reader = Reader::new(&bytes[..]);
        let entry = reader.next().unwrap().unwrap();
        assert_eq!(entry.path, path.as_bytes());
        assert_eq!(entry.size, size as u64);
        assert_eq!(entry.mtime, mtime);
        let mut back = Vec::new();
        reader.read_to_end(&mut back).unwrap();
        assert_eq!(back, data);
        let dir = reader.next().unwrap().unwrap();
        assert_eq!(dir.kind, Kind::Directory);
        assert!(reader.next().unwrap().is_none());
    }

    #[test]
    fn short_long_and_split_names_round_trip() {
        round_trip("a.txt", 10, (1, 0));
        round_trip("a.txt", 0, (0, 0));
        round_trip(&format!("{}/{}", "d".repeat(120), "f.txt"), 700, (99, 0));
        round_trip(&"n".repeat(300), 513, (99, 0));
        round_trip("é/ü.txt", 3, (99, 500_000_000));
        round_trip("neg.txt", 3, (-5, 250_000_000));
        round_trip("future.txt", 3, (MAX_FIELD + 10, 0));
    }

    #[test]
    fn corrupt_headers_are_errors() {
        let junk = vec![7u8; 2048];
        assert!(Reader::new(&junk[..]).next().is_err());
        assert!(Reader::new(&b"not a tar"[..]).next().is_err());
        assert!(Reader::new(&b""[..]).next().unwrap().is_none());
    }
}
