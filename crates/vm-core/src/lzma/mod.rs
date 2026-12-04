//! Our own LZMA: the `.xz` container (CRC-32, CRC-64 and SHA-256 checks, several blocks and
//! streams), LZMA2 and LZMA1, the legacy `.lzma` format, raw filter chains, and the delta and
//! branch filters. Everything here is safe Rust with no outside library, and the same code
//! serves `std:compress`, zip method 14 and `.tar.xz` archives.

mod api;
mod crc64;
mod decode;
pub mod filters;
pub mod legacy;
mod lzma2dec;
mod lzma2enc;
mod lzmaenc;
mod matchfinder;
mod model;
mod rangedec;
mod rangeenc;
mod source;
#[cfg(test)]
mod tests;
mod xzdec;
mod xzenc;

use crate::compress::CompressFailure;
use source::SliceSource;
use xzdec::{Allowance, Target};

/// Decompresses every stream of an `.xz` file in `data`, producing at most `limit` bytes and
/// needing at most `memlimit` bytes of decoder memory.
pub fn xz_decompress(data: &[u8], limit: u64, memlimit: u64) -> Result<Vec<u8>, CompressFailure> {
    let mut out = Vec::new();
    let mut src = SliceSource::new(data);
    xzdec::decode(
        &mut src,
        &mut Target::Memory(&mut out),
        &Allowance { limit, memlimit },
    )?;
    Ok(out)
}

/// Decompresses the `.xz` streams read from `reader`, handing the output to `sink` as it is
/// produced; memory stays bounded by the dictionary and a block of output.
pub fn xz_decompress_stream<R: std::io::Read>(
    reader: R,
    limit: u64,
    memlimit: u64,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut src = source::ReadSource::new(reader);
    let result = xzdec::decode(
        &mut src,
        &mut Target::Stream(sink),
        &Allowance { limit, memlimit },
    );
    (result, src.io_error.take())
}

/// Decompresses the `.lzma` file read from `reader`, handing the output to `sink` as it is
/// produced; memory stays bounded by the dictionary and a piece of the input.
pub fn lzma_alone_decompress_stream<R: std::io::Read>(
    reader: R,
    limit: u64,
    memlimit: u64,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut src = source::ReadSource::new(reader);
    let result = legacy::alone_decode_from(&mut src, false, limit, memlimit, sink);
    (result, src.io_error.take())
}

/// Decompresses a `.lzma` file held in memory.
pub fn lzma_alone_decompress(
    data: &[u8],
    limit: u64,
    memlimit: u64,
) -> Result<Vec<u8>, CompressFailure> {
    let mut out = Vec::new();
    legacy::alone_decode(data, false, limit, memlimit, &mut |bytes| {
        out.extend_from_slice(bytes);
        Ok(())
    })?;
    Ok(out)
}

pub use lzma2enc::{LzmaOpts, DICT_SIZE_MAX, DICT_SIZE_MIN};
pub use matchfinder::MfKind;
pub use xzdec::CheckKind;
pub use xzenc::{alone_compress, raw_compress, xz_compress, FilterSpec};

pub use api::{
    alone_compress_filters, alone_compress_preset, alone_compress_stream, check_from_name,
    check_level, check_preset, compress_stream, parse_filters, parse_preset_text,
    raw_compress_filters, raw_compress_stream, raw_decompress, raw_decompress_stream,
    raw_decompress_to, xz_compress_filters, xz_compress_preset, zip_lzma_decode,
    zip_lzma_decode_stream, StreamError, ZipLzma, DEFAULT_PRESET,
};
