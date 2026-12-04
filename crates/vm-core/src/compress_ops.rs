//! The bzip2 and xz operations (`Op::Bzip2`, `Op::Xz`) of `std:compress`: pure functions of their
//! operands, so the browser VM runs them to the same bytes as the native runtime.

use crate::compress::{effective_limit, failure, CompressFailure};
use guion_model::{BigInt, Bzip2Function, Shared, Value, XzFunction};

fn bad(what: &str) -> CompressFailure {
    failure(
        "R_TYPE_INVALID",
        format!("{what} has the wrong operand types"),
    )
}

fn int_arg(value: &BigInt) -> i64 {
    match value.to_i64() {
        Some(value) => value,
        None if value.is_negative() => i64::MIN,
        None => i64::MAX,
    }
}

/// A memory limit argument: negative is `E_COMPRESS_ARGUMENT`.
fn memlimit(value: &BigInt) -> Result<u64, CompressFailure> {
    if value.is_negative() {
        return Err(failure(
            "E_COMPRESS_ARGUMENT",
            "the memory limit cannot be negative",
        ));
    }
    Ok(value.to_i64().map_or(u64::MAX, |v| v as u64))
}

fn bytes(value: Vec<u8>) -> Value {
    Value::Bytes(Shared::new(value))
}

/// Runs one `Op::Bzip2` function; the bool says whether the result is a bare `Bytes` (compress
/// without a level) rather than a `Result`.
pub fn run_bzip2(
    function: Bzip2Function,
    operands: Vec<Value>,
    decompress_ceiling: u64,
) -> Result<Value, CompressFailure> {
    let mut operands = operands.into_iter();
    let Some(Value::Bytes(data)) = operands.next() else {
        return Err(bad("bzip2"));
    };
    match function {
        Bzip2Function::Compress => Ok(bytes(crate::bzip2::compress(
            &data,
            crate::bzip2::DEFAULT_LEVEL,
        ))),
        Bzip2Function::CompressLevel => {
            let Some(Value::Int(level)) = operands.next() else {
                return Err(bad("bzip2_compress_level"));
            };
            let level = crate::bzip2::check_level(int_arg(&level))?;
            Ok(bytes(crate::bzip2::compress(&data, level)))
        }
        Bzip2Function::Decompress => {
            let Some(Value::Int(asked)) = operands.next() else {
                return Err(bad("bzip2_decompress"));
            };
            let limit = effective_limit(&asked, decompress_ceiling)?;
            Ok(bytes(crate::bzip2::decompress(&data, limit)?))
        }
    }
}

/// Runs one `Op::Xz` function.
pub fn run_xz(
    function: XzFunction,
    operands: Vec<Value>,
    decompress_ceiling: u64,
) -> Result<Value, CompressFailure> {
    let mut operands = operands.into_iter();
    let Some(Value::Bytes(data)) = operands.next() else {
        return Err(bad("xz"));
    };
    let text_of = |value: Option<Value>, what: &str| match value {
        Some(Value::Text(text)) => Ok(text.as_ref().to_owned()),
        _ => Err(bad(what)),
    };
    let int_of = |value: Option<Value>, what: &str| match value {
        Some(Value::Int(value)) => Ok(value),
        _ => Err(bad(what)),
    };
    match function {
        XzFunction::Compress => Ok(bytes(crate::lzma::xz_compress_preset(
            &data,
            crate::lzma::DEFAULT_PRESET,
            false,
            crate::lzma::CheckKind::Crc64,
        )?)),
        XzFunction::CompressPreset => {
            let preset = crate::lzma::check_preset(int_arg(&int_of(
                operands.next(),
                "xz_compress_preset",
            )?))?;
            let Some(Value::Bool(extreme)) = operands.next() else {
                return Err(bad("xz_compress_preset"));
            };
            let check =
                crate::lzma::check_from_name(&text_of(operands.next(), "xz_compress_preset")?)?;
            Ok(bytes(crate::lzma::xz_compress_preset(
                &data, preset, extreme, check,
            )?))
        }
        XzFunction::CompressFilters => {
            let filters = text_of(operands.next(), "xz_compress_filters")?;
            let check =
                crate::lzma::check_from_name(&text_of(operands.next(), "xz_compress_filters")?)?;
            Ok(bytes(crate::lzma::xz_compress_filters(
                &data, &filters, check,
            )?))
        }
        XzFunction::Decompress => {
            let limit = effective_limit(
                &int_of(operands.next(), "xz_decompress")?,
                decompress_ceiling,
            )?;
            Ok(bytes(crate::lzma::xz_decompress(&data, limit, u64::MAX)?))
        }
        XzFunction::DecompressMemlimit => {
            let limit = effective_limit(
                &int_of(operands.next(), "xz_decompress_memlimit")?,
                decompress_ceiling,
            )?;
            let mem = memlimit(&int_of(operands.next(), "xz_decompress_memlimit")?)?;
            Ok(bytes(crate::lzma::xz_decompress(&data, limit, mem)?))
        }
        XzFunction::AloneCompress => {
            let preset = crate::lzma::check_preset(int_arg(&int_of(
                operands.next(),
                "lzma_alone_compress",
            )?))?;
            let Some(Value::Bool(extreme)) = operands.next() else {
                return Err(bad("lzma_alone_compress"));
            };
            Ok(bytes(crate::lzma::alone_compress_preset(
                &data, preset, extreme,
            )?))
        }
        XzFunction::AloneCompressFilters => {
            let filters = text_of(operands.next(), "lzma_alone_compress_filters")?;
            Ok(bytes(crate::lzma::alone_compress_filters(&data, &filters)?))
        }
        XzFunction::AloneDecompress => {
            let limit = effective_limit(
                &int_of(operands.next(), "lzma_alone_decompress")?,
                decompress_ceiling,
            )?;
            let mem = memlimit(&int_of(operands.next(), "lzma_alone_decompress")?)?;
            Ok(bytes(crate::lzma::lzma_alone_decompress(
                &data, limit, mem,
            )?))
        }
        XzFunction::RawCompress => {
            let filters = text_of(operands.next(), "lzma_raw_compress")?;
            Ok(bytes(crate::lzma::raw_compress_filters(&data, &filters)?))
        }
        XzFunction::RawDecompress => {
            let filters = text_of(operands.next(), "lzma_raw_decompress")?;
            let limit = effective_limit(
                &int_of(operands.next(), "lzma_raw_decompress")?,
                decompress_ceiling,
            )?;
            let mem = memlimit(&int_of(operands.next(), "lzma_raw_decompress")?)?;
            Ok(bytes(crate::lzma::raw_decompress(
                &data, &filters, limit, mem,
            )?))
        }
    }
}
