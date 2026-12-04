//! The gzip (RFC 1952) and zlib (RFC 1950) frames around a deflate stream: headers and
//! trailers, and the typed failures every reader of them shares.

use super::crc::crc32;
use crate::compress::{failure, CompressFailure};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Raw,
    Zlib,
    Gzip,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Raw => "deflate",
            Format::Zlib => "zlib",
            Format::Gzip => "gzip",
        }
    }
}

pub fn truncated(what: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_TRUNCATED",
        format!("the {what} data ends before the stream is complete"),
    )
}

pub fn corrupt(what: &str, why: &str) -> CompressFailure {
    failure(
        "E_COMPRESS_CORRUPT",
        format!("the {what} data is not valid: {why}"),
    )
}

/// The most a gzip header may take: a longer name or comment is refused.
pub const MAX_GZIP_HEADER: usize = 1 << 20;

/// Parses a gzip header at the start of `data`. `Ok(None)` means more bytes are needed;
/// `Ok(Some(n))` is the header's length.
pub fn parse_gzip_header(data: &[u8]) -> Result<Option<usize>, CompressFailure> {
    if !data.is_empty() && data[0] != 0x1f || data.len() >= 2 && data[1] != 0x8b {
        return Err(corrupt("gzip", "bad magic number"));
    }
    if data.len() >= 3 && data[2] != 8 {
        return Err(corrupt("gzip", "unknown compression method"));
    }
    if data.len() < 10 {
        return Ok(None);
    }
    let flags = data[3];
    if flags & 0xe0 != 0 {
        return Err(corrupt("gzip", "unknown header flags set"));
    }
    let mut at = 10;
    if flags & 4 != 0 {
        if data.len() < at + 2 {
            return Ok(None);
        }
        let extra = usize::from(u16::from_le_bytes([data[at], data[at + 1]]));
        at += 2 + extra;
        if data.len() < at {
            return Ok(None);
        }
    }
    for flag in [8u8, 16u8] {
        if flags & flag != 0 {
            match data[at.min(data.len())..].iter().position(|&b| b == 0) {
                Some(end) => at += end + 1,
                None => {
                    if data.len() >= MAX_GZIP_HEADER {
                        return Err(corrupt("gzip", "the header is too long"));
                    }
                    return Ok(None);
                }
            }
        }
    }
    if flags & 2 != 0 {
        if data.len() < at + 2 {
            return Ok(None);
        }
        let stored = u16::from_le_bytes([data[at], data[at + 1]]);
        if stored != (crc32(&data[..at]) & 0xffff) as u16 {
            return Err(corrupt("gzip", "header crc mismatch"));
        }
        at += 2;
    }
    Ok(Some(at))
}

/// Parses a zlib header: two bytes. `Ok(None)` means more bytes are needed.
pub fn parse_zlib_header(data: &[u8]) -> Result<Option<usize>, CompressFailure> {
    if !data.is_empty() && (data[0] & 0x0f != 8 || data[0] >> 4 > 7) {
        return Err(corrupt("zlib", "incorrect header check"));
    }
    if data.len() < 2 {
        return Ok(None);
    }
    if (u16::from(data[0]) << 8 | u16::from(data[1])) % 31 != 0 {
        return Err(corrupt("zlib", "incorrect header check"));
    }
    if data[1] & 0x20 != 0 {
        return Err(corrupt("zlib", "a preset dictionary is needed"));
    }
    Ok(Some(2))
}

/// The 10-byte gzip header this encoder writes, for `level`.
pub fn gzip_header(level: usize) -> [u8; 10] {
    let xfl = if level == 9 {
        2
    } else if level < 2 {
        4
    } else {
        0
    };
    [0x1f, 0x8b, 8, 0, 0, 0, 0, 0, xfl, 0xff]
}

/// The 2-byte zlib header this encoder writes, for `level`.
pub fn zlib_header(level: usize) -> [u8; 2] {
    let level_flags: u16 = if level < 2 {
        0
    } else if level < 6 {
        1
    } else if level == 6 {
        2
    } else {
        3
    };
    let mut header = (8u16 + (7 << 4)) << 8 | (level_flags << 6);
    header += 31 - (header % 31);
    header.to_be_bytes()
}
