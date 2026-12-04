//! gzip (RFC 1952), zlib (RFC 1950) and tar for `std:compress` and `std:tar`.
//!
//! Every inflate path in this module counts the bytes it produces and stops at a ceiling, so a
//! small input cannot grow without bound: the in-memory functions take the caller's `max_output`
//! (capped by `[runtime] decompress_limit_bytes`), and the file and tar functions use that
//! runtime ceiling. The file functions stream through 64 KiB buffers and never hold a whole file.
//!
//! gzip input may hold several members; their output is concatenated, as `gzip -d` and Python's
//! `gzip.decompress` do. Bytes after the last member that do not begin another member, and bytes
//! after a zlib stream, are refused with `E_COMPRESS_TRAILING_DATA` rather than ignored.
use super::{host_file_path, HostPolicy, RuntimeError, Span, Value};
use crate::fs_ops::{self, file_error};
use guion_model::{BigInt, FsFunction};
use std::fs;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static PART_COUNTER: AtomicU64 = AtomicU64::new(0);

use guion_vm_core::compress::{
    failure, failure_in, gunzip_into, limit_failure, CompressFailure, CHUNK,
};
use guion_vm_core::deflate::{EncodeWriter, Format, InflateReader};
fn failure_error(failure: CompressFailure, span: Span) -> RuntimeError {
    RuntimeError::new(failure.code, failure.message, span)
}

fn int(value: u64) -> Value {
    Value::Int(BigInt::from_i64(i64::try_from(value).unwrap_or(i64::MAX)))
}

fn ok(value: Value) -> Value {
    Value::ResultOk(Box::new(value))
}

/// A sibling path for a file being written, renamed over the destination on success so a refused
/// or failed run leaves nothing partial behind.
pub(crate) struct PartFile {
    path: PathBuf,
    destination: PathBuf,
    done: bool,
}

impl PartFile {
    pub(crate) fn new(destination: &Path) -> Self {
        let name = destination
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let count = PART_COUNTER.fetch_add(1, Ordering::Relaxed);
        let part = format!(".{name}.guion-part-{}-{count}", std::process::id());
        PartFile {
            path: destination.with_file_name(part),
            destination: destination.to_path_buf(),
            done: false,
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn commit(mut self) -> io::Result<()> {
        fs::rename(&self.path, &self.destination)?;
        self.done = true;
        Ok(())
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        if !self.done {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn open_input(
    policy: &HostPolicy,
    path: &str,
    span: Span,
) -> Result<(PathBuf, BufReader<fs::File>), RuntimeError> {
    let resolved = host_file_path(policy, path, false, span)?;
    let file = fs::File::open(&resolved)
        .map_err(|error| file_error(&error, "R_FILE_READ", "open", path, span))?;
    if !file
        .metadata()
        .map_err(|error| file_error(&error, "R_FILE_READ", "inspect", path, span))?
        .is_file()
    {
        return Err(RuntimeError::new(
            "R_FILE_READ",
            format!("cannot read `{path}`: it is not a regular file"),
            span,
        ));
    }
    Ok((resolved, BufReader::with_capacity(CHUNK, file)))
}

fn create_part(
    destination: &Path,
    shown: &str,
    span: Span,
) -> Result<(PartFile, BufWriter<fs::File>), RuntimeError> {
    let part = PartFile::new(destination);
    let file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&part.path)
        .map_err(|error| {
            file_error(&error, "R_FILE_WRITE", "create a file next to", shown, span)
        })?;
    Ok((part, BufWriter::with_capacity(CHUNK, file)))
}

pub(crate) fn run_file_function(
    policy: &HostPolicy,
    function: FsFunction,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    match function {
        FsFunction::GzipCompressFile => gzip_compress_file(policy, operands, None, span),
        FsFunction::GzipCompressFileLevel => gzip_compress_file(policy, operands, Some(2), span),
        FsFunction::GzipDecompressFile => gzip_decompress_file(policy, operands, span),
        FsFunction::ZstdCompressFile => zstd_compress_file(policy, operands, span),
        FsFunction::ZstdDecompressFile => zstd_decompress_file(policy, operands, span),
        FsFunction::BrotliCompressFile => brotli_compress_file(policy, operands, span),
        FsFunction::BrotliDecompressFile => brotli_decompress_file(policy, operands, span),
        FsFunction::Bzip2CompressFile
        | FsFunction::XzCompressFile
        | FsFunction::LzmaAloneCompressFile
        | FsFunction::LzmaRawCompressFile => {
            lzma_family_compress_file(policy, function, operands, span)
        }
        FsFunction::Bzip2DecompressFile
        | FsFunction::XzDecompressFile
        | FsFunction::LzmaAloneDecompressFile
        | FsFunction::LzmaRawDecompressFile => {
            lzma_family_decompress_file(policy, function, operands, span)
        }
        FsFunction::TarWrite => tar_write(policy, operands, span),
        FsFunction::TarRead => tar_read(policy, operands, span),
        FsFunction::TarList => tar_list(policy, operands, span),
        FsFunction::TarWriteCompressed => tar_write_compressed(policy, operands, span),
        FsFunction::TarReadCompressed => tar_read_compressed(policy, operands, span),
        FsFunction::TarListCompressed => tar_list_compressed(policy, operands, span),
        FsFunction::ZipList
        | FsFunction::ZipReadEntry
        | FsFunction::ZipExtract
        | FsFunction::ZipWrite
        | FsFunction::ZipWriteMethod => crate::zip_ops::run(policy, function, operands, span),
        _ => unreachable!("not a compression function"),
    }
}

fn gzip_compress_file(
    policy: &HostPolicy,
    operands: &[String],
    level_operand: Option<usize>,
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    // The wrapper passes the Int level as its decimal text, as `fs_set_mode` passes its mode.
    let level = match level_operand {
        None => guion_vm_core::deflate::DEFAULT_LEVEL,
        Some(index) => {
            let level = BigInt::parse(operands[index].as_str()).map_err(|_| {
                RuntimeError::new("R_TYPE_INVALID", "the gzip level must be an Int", span)
            })?;
            guion_vm_core::deflate::check_level(level.to_i64().unwrap_or(i64::MAX))
                .map_err(|found| failure_error(found, span))?
        }
    };
    let (source_path, mut input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let (part, writer) = create_part(&destination_path, destination, span)?;
    let mut encoder = EncodeWriter::new(writer, level, Format::Gzip);
    io::copy(&mut input, &mut encoder)
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "compress", source, span))?;
    let mut writer = encoder
        .finish()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    let written = writer
        .get_ref()
        .metadata()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "inspect", destination, span))?
        .len();
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(written)))
}

fn gzip_decompress_file(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    let (source_path, mut input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let mut write_failure: Option<io::Error> = None;
    let mut sink = |chunk: &[u8]| match writer.write_all(chunk) {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = format!("cannot write `{destination}`: {error}");
            write_failure = Some(error);
            Err(failure("R_FILE_WRITE", message))
        }
    };
    let produced = gunzip_into(&mut input, &mut sink, policy.decompress_limit_bytes as u64);
    let produced = match produced {
        Ok(produced) => produced,
        Err(found) => {
            if let Some(error) = write_failure {
                return Err(file_error(
                    &error,
                    "R_FILE_WRITE",
                    "write",
                    destination,
                    span,
                ));
            }
            return Err(failure_error(found, span));
        }
    };
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(produced)))
}

fn zstd_compress_file(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    // The wrapper passes the Int level as its decimal text, as `fs_set_mode` passes its mode.
    let level = BigInt::parse(operands[2].as_str())
        .map_err(|_| RuntimeError::new("R_TYPE_INVALID", "zstd level must be an Int", span))?;
    let level = guion_vm_core::zstd::check_level(level.to_i64().unwrap_or(i64::MAX))
        .map_err(|found| failure_error(found, span))?;
    let (source_path, input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let size = input
        .get_ref()
        .metadata()
        .map_err(|error| file_error(&error, "R_FILE_READ", "inspect", source, span))?
        .len();
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let written =
        guion_vm_core::zstd::compress_stream(input, size, level, &mut writer).map_err(|error| {
            match error {
                guion_vm_core::zstd::StreamError::Read(error) => {
                    file_error(&error, "R_FILE_READ", "read", source, span)
                }
                guion_vm_core::zstd::StreamError::Write(error) => {
                    file_error(&error, "R_FILE_WRITE", "write", destination, span)
                }
                guion_vm_core::zstd::StreamError::Shrank => RuntimeError::new(
                    "R_FILE_READ",
                    format!("`{source}` became shorter while it was being compressed"),
                    span,
                ),
            }
        })?;
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(written)))
}

fn zstd_decompress_file(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    let (source_path, input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let mut write_failure: Option<io::Error> = None;
    let mut sink = |chunk: &[u8]| match writer.write_all(chunk) {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = format!("cannot write `{destination}`: {error}");
            write_failure = Some(error);
            Err(failure("R_FILE_WRITE", message))
        }
    };
    let (produced, read_failure) = guion_vm_core::zstd::decompress_stream(
        input,
        policy.decompress_limit_bytes as u64,
        &mut sink,
    );
    let produced = match produced {
        Ok(produced) => produced,
        Err(found) => {
            if let Some(error) = write_failure {
                return Err(file_error(
                    &error,
                    "R_FILE_WRITE",
                    "write",
                    destination,
                    span,
                ));
            }
            if let Some(error) = read_failure {
                return Err(file_error(&error, "R_FILE_READ", "read", source, span));
            }
            return Err(failure_error(found, span));
        }
    };
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(produced)))
}

fn brotli_compress_file(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    // The wrapper passes the Int quality as its decimal text, as `fs_set_mode` passes its mode.
    let quality = BigInt::parse(operands[2].as_str())
        .map_err(|_| RuntimeError::new("R_TYPE_INVALID", "Brotli quality must be an Int", span))?;
    let quality = guion_vm_core::brotli::check_quality(quality.to_i64().unwrap_or(i64::MAX))
        .map_err(|found| failure_error(found, span))?;
    let (source_path, input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let size = input
        .get_ref()
        .metadata()
        .map_err(|error| file_error(&error, "R_FILE_READ", "inspect", source, span))?
        .len();
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let written = guion_vm_core::brotli::compress_stream(
        input,
        size,
        quality,
        guion_vm_core::brotli::DEFAULT_WINDOW_LOG,
        &mut writer,
    )
    .map_err(|error| match error {
        guion_vm_core::brotli::StreamError::Read(error) => {
            file_error(&error, "R_FILE_READ", "read", source, span)
        }
        guion_vm_core::brotli::StreamError::Write(error) => {
            file_error(&error, "R_FILE_WRITE", "write", destination, span)
        }
        guion_vm_core::brotli::StreamError::Shrank => RuntimeError::new(
            "R_FILE_READ",
            format!("`{source}` became shorter while it was being compressed"),
            span,
        ),
    })?;
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(written)))
}

fn brotli_decompress_file(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    let (source_path, input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let mut write_failure: Option<io::Error> = None;
    let mut sink = |chunk: &[u8]| match writer.write_all(chunk) {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = format!("cannot write `{destination}`: {error}");
            write_failure = Some(error);
            Err(failure("R_FILE_WRITE", message))
        }
    };
    let (produced, read_failure) = guion_vm_core::brotli::decompress_stream(
        input,
        policy.decompress_limit_bytes as u64,
        guion_vm_core::brotli::DEFAULT_MAX_WINDOW_LOG,
        &mut sink,
    );
    let produced = match produced {
        Ok(produced) => produced,
        Err(found) => {
            if let Some(error) = write_failure {
                return Err(file_error(
                    &error,
                    "R_FILE_WRITE",
                    "write",
                    destination,
                    span,
                ));
            }
            if let Some(error) = read_failure {
                return Err(file_error(&error, "R_FILE_READ", "read", source, span));
            }
            return Err(failure_error(found, span));
        }
    };
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(produced)))
}

// ---------------------------------------------------------------------------------------------
// bzip2, xz and LZMA files

/// Why a compression job over a file stopped.
enum JobError {
    Read(io::Error),
    Write(io::Error),
    Shrank,
    Failure(CompressFailure),
}

fn text_int(text: &str, what: &str, span: Span) -> Result<i64, RuntimeError> {
    BigInt::parse(text)
        .map_err(|_| RuntimeError::new("R_TYPE_INVALID", format!("{what} must be an Int"), span))
        .map(|value| value.to_i64().unwrap_or(i64::MAX))
}

fn lzma_family_compress_file(
    policy: &HostPolicy,
    function: FsFunction,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    let setting = operands[2].as_str();
    // Check the setting before touching either file.
    enum Job {
        Bzip2(u32),
        Xz(u32, bool),
        Alone(u32, bool),
        Raw(String),
    }
    let job = match function {
        FsFunction::Bzip2CompressFile => Job::Bzip2(
            guion_vm_core::bzip2::check_level(text_int(setting, "the bzip2 level", span)?)
                .map_err(|found| failure_error(found, span))?,
        ),
        FsFunction::XzCompressFile | FsFunction::LzmaAloneCompressFile => {
            let (preset, extreme) = if setting == "-1" {
                (guion_vm_core::lzma::DEFAULT_PRESET, false)
            } else {
                guion_vm_core::lzma::parse_preset_text(setting)
                    .map_err(|found| failure_error(found, span))?
            };
            if function == FsFunction::XzCompressFile {
                Job::Xz(preset, extreme)
            } else {
                Job::Alone(preset, extreme)
            }
        }
        _ => {
            // Validate the chain now so a bad one is E_COMPRESS_ARGUMENT before any file work.
            guion_vm_core::lzma::parse_filters(setting)
                .map_err(|found| failure_error(found, span))?;
            Job::Raw(setting.to_owned())
        }
    };
    let (source_path, mut input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let size = input
        .get_ref()
        .metadata()
        .map_err(|error| file_error(&error, "R_FILE_READ", "inspect", source, span))?
        .len();
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let outcome: Result<u64, JobError> = match job {
        Job::Bzip2(level) => guion_vm_core::bzip2::compress_stream(input, size, level, &mut writer)
            .map_err(|error| match error {
                guion_vm_core::bzip2::StreamError::Read(error) => JobError::Read(error),
                guion_vm_core::bzip2::StreamError::Write(error) => JobError::Write(error),
                guion_vm_core::bzip2::StreamError::Shrank => JobError::Shrank,
            }),
        Job::Xz(preset, extreme) => guion_vm_core::lzma::compress_stream(
            input,
            size,
            preset,
            extreme,
            guion_vm_core::lzma::CheckKind::Crc64,
            &mut writer,
        )
        .map_err(lzma_stream_error),
        Job::Alone(preset, extreme) => {
            guion_vm_core::lzma::alone_compress_stream(input, size, preset, extreme, &mut writer)
                .map_err(lzma_stream_error)
        }
        Job::Raw(filters) => {
            let mut data = Vec::new();
            match input.read_to_end(&mut data) {
                Err(error) => Err(JobError::Read(error)),
                Ok(_) => guion_vm_core::lzma::raw_compress_filters(&data, &filters)
                    .map_err(JobError::Failure)
                    .and_then(|packed| {
                        writer
                            .write_all(&packed)
                            .map(|()| packed.len() as u64)
                            .map_err(JobError::Write)
                    }),
            }
        }
    };
    let written = outcome.map_err(|error| match error {
        JobError::Read(error) => file_error(&error, "R_FILE_READ", "read", source, span),
        JobError::Write(error) => file_error(&error, "R_FILE_WRITE", "write", destination, span),
        JobError::Shrank => RuntimeError::new(
            "R_FILE_READ",
            format!("`{source}` became shorter while it was being compressed"),
            span,
        ),
        JobError::Failure(found) => failure_error(found, span),
    })?;
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(written)))
}

fn lzma_stream_error(error: guion_vm_core::lzma::StreamError) -> JobError {
    match error {
        guion_vm_core::lzma::StreamError::Read(error) => JobError::Read(error),
        guion_vm_core::lzma::StreamError::Write(error) => JobError::Write(error),
        guion_vm_core::lzma::StreamError::Shrank => JobError::Shrank,
    }
}

fn lzma_family_decompress_file(
    policy: &HostPolicy,
    function: FsFunction,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (source, destination) = (operands[0].as_str(), operands[1].as_str());
    let filters = operands.get(2).cloned();
    if let Some(chain) = &filters {
        guion_vm_core::lzma::parse_filters(chain).map_err(|found| failure_error(found, span))?;
    }
    let (source_path, mut input) = open_input(policy, source, span)?;
    let destination_path = host_file_path(policy, destination, true, span)?;
    if same_file(&source_path, &destination_path) {
        return Err(RuntimeError::new(
            "R_FILE_WRITE",
            "the source and destination are the same file",
            span,
        ));
    }
    let (part, mut writer) = create_part(&destination_path, destination, span)?;
    let mut write_failure: Option<io::Error> = None;
    let mut sink = |chunk: &[u8]| match writer.write_all(chunk) {
        Ok(()) => Ok(()),
        Err(error) => {
            let message = format!("cannot write `{destination}`: {error}");
            write_failure = Some(error);
            Err(failure("R_FILE_WRITE", message))
        }
    };
    let limit = policy.decompress_limit_bytes as u64;
    let (produced, read_failure) = match function {
        FsFunction::Bzip2DecompressFile => {
            guion_vm_core::bzip2::decompress_stream(input, limit, &mut sink)
        }
        FsFunction::XzDecompressFile => {
            guion_vm_core::lzma::xz_decompress_stream(input, limit, u64::MAX, &mut sink)
        }
        _ => {
            // `.lzma` and raw streams have no block structure to stream by: the compressed file
            // is read whole, the output goes to the file as it is produced.
            let mut packed = Vec::new();
            match input.read_to_end(&mut packed) {
                Err(error) => (Err(failure("R_FILE_READ", "read failed")), Some(error)),
                Ok(_) => {
                    let result = if function == FsFunction::LzmaAloneDecompressFile {
                        guion_vm_core::lzma::legacy::alone_decode(
                            &packed,
                            false,
                            limit,
                            u64::MAX,
                            &mut sink,
                        )
                    } else {
                        guion_vm_core::lzma::raw_decompress_to(
                            &packed,
                            filters.as_deref().unwrap_or(""),
                            limit,
                            u64::MAX,
                            &mut sink,
                        )
                    };
                    (result, None)
                }
            }
        }
    };
    let produced = match produced {
        Ok(produced) => produced,
        Err(found) => {
            if let Some(error) = write_failure {
                return Err(file_error(
                    &error,
                    "R_FILE_WRITE",
                    "write",
                    destination,
                    span,
                ));
            }
            if let Some(error) = read_failure {
                return Err(file_error(&error, "R_FILE_READ", "read", source, span));
            }
            return Err(failure_error(found, span));
        }
    };
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", destination, span))?;
    Ok(ok(int(produced)))
}

// ---------------------------------------------------------------------------------------------
// tar

use crate::tar::{Entry as TarEntry, Kind as TarKind, Reader as TarReader, Writer as TarWriter};

/// How a tar archive is compressed on disk.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Codec {
    None,
    Gzip,
    Zstd,
    Brotli,
    Bzip2,
    Xz,
    /// Reading only: gzip or zstd by magic number, otherwise plain tar.
    Auto,
}

fn parse_codec(name: &str, reading: bool, span: Span) -> Result<Codec, RuntimeError> {
    match name {
        "none" => Ok(Codec::None),
        "gzip" => Ok(Codec::Gzip),
        "zstd" => Ok(Codec::Zstd),
        "brotli" => Ok(Codec::Brotli),
        "bzip2" => Ok(Codec::Bzip2),
        "xz" => Ok(Codec::Xz),
        "auto" if reading => Ok(Codec::Auto),
        other => Err(failure_error(
            failure(
                "E_COMPRESS_ARGUMENT",
                format!(
                    "the compression must be \"gzip\", \"zstd\", \"brotli\", \"bzip2\", \"xz\" or \"none\"{}, not `{other}`",
                    if reading { " (or \"auto\")" } else { "" }
                ),
            ),
            span,
        )),
    }
}

fn is_compressed_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".gz") || lower.ends_with(".tgz")
}

fn unsafe_path(message: impl Into<String>) -> CompressFailure {
    failure("E_TAR_UNSAFE_PATH", message)
}

fn tar_failure(error: &io::Error) -> CompressFailure {
    if let Some(found) = failure_in(error) {
        return found;
    }
    failure(
        "E_TAR_CORRUPT",
        format!("the tar archive is not valid: {error}"),
    )
}

/// Walks `directory` in sorted order, appending entries named relative to it.
fn append_tree<W: Write>(
    builder: &mut TarWriter<W>,
    root: &Path,
    relative: &Path,
    count: &mut usize,
    max_entries: usize,
) -> Result<(), CompressFailure> {
    let directory = root.join(relative);
    let mut names = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|error| {
        failure(
            "R_FILE_READ",
            format!("cannot list `{}`: {error}", directory.display()),
        )
    })? {
        let entry = entry.map_err(|error| failure("R_FILE_READ", error.to_string()))?;
        names.push(entry.file_name());
    }
    names.sort();
    for name in names {
        let child = relative.join(&name);
        let full = root.join(&child);
        let shown = child.to_string_lossy().into_owned();
        let Some(text) = child.to_str() else {
            return Err(unsafe_path(format!(
                "`{shown}` is not a valid UTF-8 name and cannot be archived"
            )));
        };
        let metadata = fs::symlink_metadata(&full).map_err(|error| {
            failure("R_FILE_READ", format!("cannot inspect `{shown}`: {error}"))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(unsafe_path(format!(
                "`{shown}` is a symbolic link; tar_write does not archive links"
            )));
        }
        *count += 1;
        if *count > max_entries {
            return Err(failure(
                "E_TAR_LIMIT",
                format!("the directory holds more than {max_entries} entries"),
            ));
        }
        let written =
            |error: io::Error| failure("R_FILE_WRITE", format!("cannot write `{shown}`: {error}"));
        if metadata.is_dir() {
            let name = format!("{text}/");
            builder
                .append(
                    name.as_bytes(),
                    TarKind::Directory,
                    0o755,
                    (0, 0),
                    0,
                    &[],
                    &mut io::empty(),
                )
                .map_err(written)?;
            append_tree(builder, root, &child, count, max_entries)?;
        } else if metadata.is_file() {
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 != 0 {
                    0o755
                } else {
                    0o644
                }
            };
            #[cfg(not(unix))]
            let mode = 0o644;
            let file = fs::File::open(&full).map_err(|error| {
                failure("R_FILE_READ", format!("cannot open `{shown}`: {error}"))
            })?;
            builder
                .append(
                    text.as_bytes(),
                    TarKind::File,
                    mode,
                    (0, 0),
                    metadata.len(),
                    &[],
                    &mut BufReader::with_capacity(CHUNK, file),
                )
                .map_err(written)?;
        } else {
            return Err(failure(
                "E_TAR_UNSUPPORTED_ENTRY",
                format!("`{shown}` is neither a regular file nor a directory"),
            ));
        }
    }
    Ok(())
}

fn tar_write(policy: &HostPolicy, operands: &[String], span: Span) -> Result<Value, RuntimeError> {
    let codec = if is_compressed_name(&operands[1]) {
        Codec::Gzip
    } else {
        Codec::None
    };
    write_tar(
        policy,
        &operands[0],
        &operands[1],
        codec,
        guion_vm_core::deflate::DEFAULT_LEVEL as i64,
        span,
    )
}

fn tar_write_compressed(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let codec = parse_codec(&operands[2], false, span)?;
    let level = BigInt::parse(operands[3].as_str())
        .map_err(|_| RuntimeError::new("R_TYPE_INVALID", "the tar level must be an Int", span))?
        .to_i64()
        .unwrap_or(i64::MAX);
    let level = if level == -1 {
        match codec {
            Codec::Gzip => guion_vm_core::deflate::DEFAULT_LEVEL as i64,
            Codec::Zstd => i64::from(guion_vm_core::zstd::DEFAULT_LEVEL),
            Codec::Bzip2 => i64::from(guion_vm_core::bzip2::DEFAULT_LEVEL),
            Codec::Xz => i64::from(guion_vm_core::lzma::DEFAULT_PRESET),
            _ => 5,
        }
    } else {
        level
    };
    match codec {
        Codec::Gzip => {
            guion_vm_core::deflate::check_level(level)
                .map_err(|found| failure_error(found, span))?;
        }
        Codec::Zstd => {
            guion_vm_core::zstd::check_level(level).map_err(|found| failure_error(found, span))?;
        }
        Codec::Brotli => {
            guion_vm_core::brotli::check_quality(level)
                .map_err(|found| failure_error(found, span))?;
        }
        Codec::Bzip2 => {
            guion_vm_core::bzip2::check_level(level).map_err(|found| failure_error(found, span))?;
        }
        Codec::Xz => {
            guion_vm_core::lzma::check_level(level).map_err(|found| failure_error(found, span))?;
        }
        _ => {}
    }
    write_tar(policy, &operands[0], &operands[1], codec, level, span)
}

fn write_tar(
    policy: &HostPolicy,
    directory: &str,
    archive: &str,
    codec: Codec,
    level: i64,
    span: Span,
) -> Result<Value, RuntimeError> {
    let root = host_file_path(policy, directory, false, span)?;
    if !root.is_dir() {
        return Err(RuntimeError::new(
            "R_FILE_READ",
            format!("cannot archive `{directory}`: it is not a directory"),
            span,
        ));
    }
    let archive_path = host_file_path(policy, archive, true, span)?;
    if archive_path.starts_with(&root) {
        return Err(failure_error(
            unsafe_path(format!(
                "`{archive}` would be written inside the directory `{directory}` it archives"
            )),
            span,
        ));
    }
    let (part, writer) = create_part(&archive_path, archive, span)?;
    let mut count = 0usize;
    let max_entries = policy.max_collection_items;
    let finish_error =
        |error: io::Error| failure("R_FILE_WRITE", format!("cannot write `{archive}`: {error}"));
    let walked: Result<BufWriter<fs::File>, CompressFailure> = match codec {
        Codec::Gzip => {
            let mut builder = TarWriter::new(EncodeWriter::new(writer, level as u32, Format::Gzip));
            append_tree(&mut builder, &root, Path::new(""), &mut count, max_entries).and_then(
                |()| {
                    builder
                        .finish()
                        .and_then(EncodeWriter::finish)
                        .map_err(finish_error)
                },
            )
        }
        Codec::Zstd | Codec::Brotli | Codec::Bzip2 | Codec::Xz => {
            // The plain tar goes to a sibling temporary file, then through the compressor.
            let (scratch, scratch_writer) = create_part(&archive_path, archive, span)?;
            (|| -> Result<BufWriter<fs::File>, CompressFailure> {
                let mut builder = TarWriter::new(scratch_writer);
                let built =
                    append_tree(&mut builder, &root, Path::new(""), &mut count, max_entries)
                        .and_then(|()| builder.finish().map_err(finish_error));
                let mut scratch_writer = built?;
                scratch_writer
                    .flush()
                    .map_err(|error| file_error_failure(&error, archive))?;
                drop(scratch_writer);
                let input = fs::File::open(scratch.path())
                    .map_err(|error| file_error_failure(&error, archive))?;
                let size = input
                    .metadata()
                    .map_err(|error| file_error_failure(&error, archive))?
                    .len();
                let mut writer = writer;
                let outcome = if codec == Codec::Bzip2 {
                    guion_vm_core::bzip2::compress_stream(
                        BufReader::with_capacity(CHUNK, input),
                        size,
                        level as u32,
                        &mut writer,
                    )
                    .map(|_| ())
                    .map_err(|error| match error {
                        guion_vm_core::bzip2::StreamError::Read(error)
                        | guion_vm_core::bzip2::StreamError::Write(error) => {
                            file_error_failure(&error, archive)
                        }
                        guion_vm_core::bzip2::StreamError::Shrank => {
                            failure("R_FILE_READ", "the archive became shorter while compressed")
                        }
                    })
                } else if codec == Codec::Xz {
                    let (preset, extreme) =
                        guion_vm_core::lzma::check_level(level).expect("the level was checked");
                    guion_vm_core::lzma::compress_stream(
                        BufReader::with_capacity(CHUNK, input),
                        size,
                        preset,
                        extreme,
                        guion_vm_core::lzma::CheckKind::Crc64,
                        &mut writer,
                    )
                    .map(|_| ())
                    .map_err(|error| match error {
                        guion_vm_core::lzma::StreamError::Read(error)
                        | guion_vm_core::lzma::StreamError::Write(error) => {
                            file_error_failure(&error, archive)
                        }
                        guion_vm_core::lzma::StreamError::Shrank => {
                            failure("R_FILE_READ", "the archive became shorter while compressed")
                        }
                    })
                } else if codec == Codec::Zstd {
                    guion_vm_core::zstd::compress_stream(
                        BufReader::with_capacity(CHUNK, input),
                        size,
                        level as i32,
                        &mut writer,
                    )
                    .map(|_| ())
                    .map_err(|error| stream_failure_zstd(error, archive))
                } else {
                    guion_vm_core::brotli::compress_stream(
                        BufReader::with_capacity(CHUNK, input),
                        size,
                        level as u32,
                        guion_vm_core::brotli::DEFAULT_WINDOW_LOG,
                        &mut writer,
                    )
                    .map(|_| ())
                    .map_err(|error| stream_failure_brotli(error, archive))
                };
                outcome.map(|()| writer)
            })()
        }
        _ => {
            let mut builder = TarWriter::new(writer);
            append_tree(&mut builder, &root, Path::new(""), &mut count, max_entries)
                .and_then(|()| builder.finish().map_err(finish_error))
        }
    };
    let mut writer = walked.map_err(|found| failure_error(found, span))?;
    writer
        .flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", archive, span))?;
    drop(writer);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", archive, span))?;
    Ok(ok(int(count as u64)))
}

fn file_error_failure(error: &io::Error, path: &str) -> CompressFailure {
    failure("R_FILE_WRITE", format!("cannot write `{path}`: {error}"))
}

fn stream_failure_zstd(error: guion_vm_core::zstd::StreamError, path: &str) -> CompressFailure {
    match error {
        guion_vm_core::zstd::StreamError::Read(error)
        | guion_vm_core::zstd::StreamError::Write(error) => file_error_failure(&error, path),
        guion_vm_core::zstd::StreamError::Shrank => {
            failure("R_FILE_READ", "the archive became shorter while compressed")
        }
    }
}

fn stream_failure_brotli(error: guion_vm_core::brotli::StreamError, path: &str) -> CompressFailure {
    match error {
        guion_vm_core::brotli::StreamError::Read(error)
        | guion_vm_core::brotli::StreamError::Write(error) => file_error_failure(&error, path),
        guion_vm_core::brotli::StreamError::Shrank => {
            failure("R_FILE_READ", "the archive became shorter while compressed")
        }
    }
}

/// A `Read` fed by a decompressor running on its own thread, so a zstd or Brotli archive streams
/// through bounded memory. Dropping it stops the thread at its next chunk.
struct PipeReader {
    receiver: std::sync::mpsc::Receiver<io::Result<Vec<u8>>>,
    current: Vec<u8>,
    at: usize,
}

impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.current.len() {
            match self.receiver.recv() {
                Ok(Ok(chunk)) => {
                    self.current = chunk;
                    self.at = 0;
                }
                Ok(Err(error)) => return Err(error),
                Err(_) => return Ok(0),
            }
        }
        let count = buf.len().min(self.current.len() - self.at);
        buf[..count].copy_from_slice(&self.current[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

fn pipe_decompressor(
    input: BufReader<fs::File>,
    codec: Codec,
    limit: u64,
    shown: String,
) -> PipeReader {
    let (sender, receiver) = std::sync::mpsc::sync_channel::<io::Result<Vec<u8>>>(4);
    std::thread::spawn(move || {
        let mut gone = false;
        let mut sink = |chunk: &[u8]| {
            if sender.send(Ok(chunk.to_vec())).is_err() {
                gone = true;
                return Err(failure("R_FILE_WRITE", "the reader stopped"));
            }
            Ok(())
        };
        let (result, read_failure) = if codec == Codec::Zstd {
            guion_vm_core::zstd::decompress_stream(input, limit, &mut sink)
        } else if codec == Codec::Bzip2 {
            guion_vm_core::bzip2::decompress_stream(input, limit, &mut sink)
        } else if codec == Codec::Xz {
            guion_vm_core::lzma::xz_decompress_stream(input, limit, u64::MAX, &mut sink)
        } else {
            guion_vm_core::brotli::decompress_stream(
                input,
                limit,
                guion_vm_core::brotli::DEFAULT_MAX_WINDOW_LOG,
                &mut sink,
            )
        };
        if let Err(found) = result {
            if gone {
                return;
            }
            let error = match read_failure {
                Some(error) => {
                    io::Error::new(error.kind(), format!("cannot read `{shown}`: {error}"))
                }
                None => io::Error::new(io::ErrorKind::InvalidData, found),
            };
            let _ = sender.send(Err(error));
        }
    });
    PipeReader {
        receiver,
        current: Vec::new(),
        at: 0,
    }
}

/// Opens an archive for reading, undoing the compression named (or, for `Auto`, found by magic
/// number: gzip, zstd, bzip2 or xz).
fn open_archive(
    policy: &HostPolicy,
    path: &str,
    codec: Codec,
    span: Span,
) -> Result<Box<dyn Read>, RuntimeError> {
    let (_, mut file) = open_input(policy, path, span)?;
    let magic = file
        .fill_buf()
        .map_err(|error| file_error(&error, "R_FILE_READ", "read", path, span))?;
    let limit = policy.decompress_limit_bytes as u64;
    let codec = match codec {
        Codec::Auto if magic.len() >= 2 && magic[0] == 0x1f && magic[1] == 0x8b => Codec::Gzip,
        Codec::Auto if magic.len() >= 4 && magic[..4] == [0x28, 0xb5, 0x2f, 0xfd] => Codec::Zstd,
        Codec::Auto
            if magic.len() >= 4 && &magic[..3] == b"BZh" && (b'1'..=b'9').contains(&magic[3]) =>
        {
            Codec::Bzip2
        }
        Codec::Auto if magic.len() >= 6 && magic[..6] == [0xfd, b'7', b'z', b'X', b'Z', 0] => {
            Codec::Xz
        }
        Codec::Auto => Codec::None,
        other => other,
    };
    Ok(match codec {
        Codec::Gzip => Box::new(InflateReader::new(file, Format::Gzip, limit)),
        Codec::Zstd | Codec::Brotli | Codec::Bzip2 | Codec::Xz => {
            Box::new(pipe_decompressor(file, codec, limit, path.to_owned()))
        }
        _ => Box::new(file),
    })
}

pub(crate) use guion_vm_core::compress::{safe_link_target, safe_relative};

pub(crate) fn join_destination(destination: &str, parts: &[String]) -> String {
    let mut path = destination.trim_end_matches('/').to_owned();
    if path.is_empty() {
        path.push('.');
    }
    for part in parts {
        path.push('/');
        path.push_str(part);
    }
    path
}

fn tar_read(policy: &HostPolicy, operands: &[String], span: Span) -> Result<Value, RuntimeError> {
    read_tar(policy, &operands[0], &operands[1], Codec::Auto, span)
}

fn tar_read_compressed(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let codec = parse_codec(&operands[2], true, span)?;
    read_tar(policy, &operands[0], &operands[1], codec, span)
}

fn read_tar(
    policy: &HostPolicy,
    archive: &str,
    destination: &str,
    codec: Codec,
    span: Span,
) -> Result<Value, RuntimeError> {
    let reader = open_archive(policy, archive, codec, span)?;
    host_file_path(policy, destination, true, span)?;
    fs_ops::make_dir_all(policy, destination.trim_end_matches('/'), span)?;
    let mut entries = TarReader::new(reader);
    let limit = policy.decompress_limit_bytes as u64;
    let mut written_total = 0u64;
    let mut links: Vec<Vec<String>> = Vec::new();
    let mut count = 0usize;
    loop {
        let entry: TarEntry = match entries.next() {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(error) => return Err(failure_error(tar_failure(&error), span)),
        };
        let name = String::from_utf8(entry.path.clone()).map_err(|_| {
            failure_error(
                unsafe_path("an entry name is not valid UTF-8".to_owned()),
                span,
            )
        })?;
        let parts = safe_relative(&name, "entry", "E_TAR_UNSAFE_PATH")
            .map_err(|found| failure_error(found, span))?;
        if parts.is_empty() {
            // The archive's own root ("./"): nothing to create.
            continue;
        }
        count += 1;
        if count > policy.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "tar archive exceeds the configured collection limit",
                span,
            ));
        }
        // An entry below an earlier link entry would be written through that link.
        if links
            .iter()
            .any(|link| parts.len() > link.len() && parts.starts_with(link))
        {
            return Err(failure_error(
                unsafe_path(format!(
                    "entry `{name}` lies below a symbolic link in the archive"
                )),
                span,
            ));
        }
        let target_string = join_destination(destination, &parts);
        match entry.kind {
            TarKind::Directory => {
                fs_ops::make_dir_all(policy, &target_string, span)?;
            }
            TarKind::File => {
                let size = entry.size;
                if written_total.saturating_add(size) > limit {
                    return Err(failure_error(limit_failure(limit), span));
                }
                if parts.len() > 1 {
                    let parent = join_destination(destination, &parts[..parts.len() - 1]);
                    fs_ops::make_dir_all(policy, &parent, span)?;
                }
                let resolved = host_file_path(policy, &target_string, true, span)?;
                let mut file = fs::File::create(&resolved).map_err(|error| {
                    file_error(&error, "R_FILE_WRITE", "create", &target_string, span)
                })?;
                let copied =
                    io::copy(&mut entries.by_ref().take(size), &mut file).map_err(|error| {
                        match failure_in(&error) {
                            Some(found) => failure_error(found, span),
                            None => {
                                file_error(&error, "R_FILE_WRITE", "extract", &target_string, span)
                            }
                        }
                    })?;
                if copied < size {
                    return Err(failure_error(
                        failure(
                            "E_TAR_CORRUPT",
                            format!("the entry `{name}` ends before its recorded size"),
                        ),
                        span,
                    ));
                }
                written_total += copied;
                #[cfg(unix)]
                if entry.mode & 0o111 != 0 {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&resolved, fs::Permissions::from_mode(0o755));
                }
            }
            TarKind::Symlink | TarKind::Hardlink => {
                let link = entry.link.clone().ok_or_else(|| {
                    failure_error(unsafe_path(format!("link `{name}` has no target")), span)
                })?;
                let link = String::from_utf8(link).map_err(|_| {
                    failure_error(
                        unsafe_path(format!("the target of link `{name}` is not valid UTF-8")),
                        span,
                    )
                })?;
                let target_parts = safe_link_target(&link, &name, "E_TAR_UNSAFE_PATH")
                    .map_err(|found| failure_error(found, span))?;
                if links
                    .iter()
                    .any(|earlier| target_parts.starts_with(earlier))
                {
                    return Err(failure_error(
                        unsafe_path(format!(
                            "link `{name}` points through another link in the archive"
                        )),
                        span,
                    ));
                }
                if entry.kind == TarKind::Symlink {
                    links.push(parts.clone());
                }
                if parts.len() > 1 {
                    let parent = join_destination(destination, &parts[..parts.len() - 1]);
                    fs_ops::make_dir_all(policy, &parent, span)?;
                }
                let resolved = host_file_path(policy, &target_string, true, span)?;
                if let Ok(existing) = fs::symlink_metadata(&resolved) {
                    if existing.is_dir() {
                        return Err(RuntimeError::new(
                            "R_FILE_WRITE",
                            format!("cannot create link `{name}`: a directory is in the way"),
                            span,
                        ));
                    }
                    let _ = fs::remove_file(&resolved);
                }
                if entry.kind == TarKind::Hardlink {
                    // A hard link names another archive entry, relative to the archive root.
                    let source_string = join_destination(destination, &target_parts);
                    let source = host_file_path(policy, &source_string, false, span)?;
                    fs::hard_link(&source, &resolved).map_err(|error| {
                        file_error(&error, "R_FILE_WRITE", "link", &target_string, span)
                    })?;
                } else {
                    #[cfg(unix)]
                    std::os::unix::fs::symlink(&link, &resolved).map_err(|error| {
                        file_error(&error, "R_FILE_WRITE", "link", &target_string, span)
                    })?;
                    #[cfg(not(unix))]
                    return Err(failure_error(
                        failure(
                            "E_TAR_UNSUPPORTED_ENTRY",
                            "symbolic links in archives are only extracted on Unix hosts",
                        ),
                        span,
                    ));
                }
            }
            TarKind::Other(flag) => {
                return Err(failure_error(
                    failure(
                        "E_TAR_UNSUPPORTED_ENTRY",
                        format!(
                            "the entry `{name}` has the unsupported type `{}`",
                            flag as char
                        ),
                    ),
                    span,
                ));
            }
        }
    }
    Ok(ok(int(count as u64)))
}

fn tar_list(policy: &HostPolicy, operands: &[String], span: Span) -> Result<Value, RuntimeError> {
    list_tar(policy, &operands[0], Codec::Auto, span)
}

fn tar_list_compressed(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let codec = parse_codec(&operands[1], true, span)?;
    list_tar(policy, &operands[0], codec, span)
}

fn list_tar(
    policy: &HostPolicy,
    archive: &str,
    codec: Codec,
    span: Span,
) -> Result<Value, RuntimeError> {
    let reader = open_archive(policy, archive, codec, span)?;
    let mut entries = TarReader::new(reader);
    let mut names = Vec::new();
    loop {
        let entry = match entries.next() {
            Ok(Some(entry)) => entry,
            Ok(None) => break,
            Err(error) => return Err(failure_error(tar_failure(&error), span)),
        };
        let mut name = String::from_utf8_lossy(&entry.path).into_owned();
        if entry.kind == TarKind::Directory && !name.ends_with('/') {
            name.push('/');
        }
        names.push(Value::Text(name.as_str().into()));
        if names.len() > policy.max_collection_items {
            return Err(RuntimeError::new(
                "R_COLLECTION_LIMIT",
                "tar listing exceeds the configured collection limit",
                span,
            ));
        }
    }
    Ok(ok(Value::from_list_items(names)))
}
