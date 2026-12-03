//! Our own zstd (RFC 8878): a complete decoder and an encoder with every level from 1 to 19,
//! dictionaries and their training, parallel and long-distance modes, and file streaming.
//! Everything here is safe Rust.

pub mod bits;
pub mod decode;
pub mod encode;
pub mod entropy;
pub mod fse;
pub mod huffman;
pub mod xxhash;

pub use decode::{content_size, Dictionary, DEFAULT_MAX_WINDOW_LOG};

use crate::compress::CompressFailure;

/// Decompresses every zstd frame of `data`, producing at most `limit` bytes.
pub fn decompress(data: &[u8], limit: u64) -> Result<Vec<u8>, CompressFailure> {
    decode::decompress(data, limit, None, DEFAULT_MAX_WINDOW_LOG)
}

#[doc(hidden)]
pub use decode::decompress_measured;

/// The level `zstd_compress` uses.
pub const DEFAULT_LEVEL: i32 = encode::params::DEFAULT_LEVEL;
pub const MIN_LEVEL: i32 = 1;
pub const MAX_LEVEL: i32 = encode::params::MAX_LEVEL;
/// The smallest and largest window a long-mode frame may ask for, as powers of two.
pub const MIN_WINDOW_LOG: u32 = 10;
pub const MAX_WINDOW_LOG: u32 = 31;
/// Inputs from here on are compressed through a sliding window (one shot), or refused where a
/// mode needs the whole input indexed at once (long mode and dictionaries): indexes are 32 bits.
pub const WHOLE_INPUT_LIMIT: u64 = 3 << 30;

fn argument(message: impl Into<String>) -> CompressFailure {
    crate::compress::failure("E_COMPRESS_ARGUMENT", message)
}

fn too_large(what: &str) -> CompressFailure {
    crate::compress::failure(
        "E_COMPRESS_LIMIT",
        format!("{what} takes an input under 3 GiB; use zstd_compress or zstd_compress_file"),
    )
}

/// Checks a compression level.
pub fn check_level(level: i64) -> Result<i32, CompressFailure> {
    if (i64::from(MIN_LEVEL)..=i64::from(MAX_LEVEL)).contains(&level) {
        Ok(level as i32)
    } else {
        Err(argument(format!(
            "the zstd level must be from {MIN_LEVEL} to {MAX_LEVEL}, not {level}"
        )))
    }
}

/// Checks a long-mode window size.
pub fn check_window_log(window_log: i64) -> Result<u32, CompressFailure> {
    if (i64::from(MIN_WINDOW_LOG)..=i64::from(MAX_WINDOW_LOG)).contains(&window_log) {
        Ok(window_log as u32)
    } else {
        Err(argument(format!(
            "the zstd window log must be from {MIN_WINDOW_LOG} to {MAX_WINDOW_LOG}, not {window_log}"
        )))
    }
}

/// Compresses `data` as one frame at `level` (1 to 19), with the content size and no checksum.
/// The output is the same bytes whatever the input's length: past 3 GiB it goes through the
/// sliding-window encoder, which makes the same blocks.
pub fn compress(data: &[u8], level: i32) -> Vec<u8> {
    if data.len() as u64 >= WHOLE_INPUT_LIMIT {
        let cp = encode::params::cparams_for(level, Some(data.len() as u64), 0);
        let mut encoder = encode::stream::StreamEncoder::new(cp, data.len() as u64, false);
        let mut out = Vec::new();
        for piece in data.chunks(64 << 20) {
            encoder.push(piece, &mut out);
        }
        encoder.finish(&mut out);
        return out;
    }
    encode::compress(
        data,
        &encode::Options {
            level,
            checksum: false,
        },
    )
}

/// Compresses `data` with long-distance matching over a window of `1 << window_log` bytes.
pub fn compress_long(data: &[u8], level: i32, window_log: u32) -> Result<Vec<u8>, CompressFailure> {
    if data.len() as u64 >= WHOLE_INPUT_LIMIT {
        return Err(too_large("zstd_compress_long"));
    }
    Ok(encode::compress_long(data, level, window_log, false))
}

/// Compresses `data` with a dictionary (raw content or the formatted kind `train_dictionary`
/// makes).
pub fn compress_with_dictionary(
    data: &[u8],
    dictionary: &[u8],
    level: i32,
) -> Result<Vec<u8>, CompressFailure> {
    if dictionary.is_empty() {
        return Err(argument("the zstd dictionary is empty"));
    }
    if (data.len() as u64).saturating_add(dictionary.len() as u64) >= WHOLE_INPUT_LIMIT {
        return Err(too_large("zstd_compress_with_dictionary"));
    }
    let dictionary = encode::dict::EncDict::parse(dictionary)?;
    Ok(encode::compress_with_dictionary(
        data,
        level,
        &dictionary,
        false,
    ))
}

/// Decompresses frames that may name `dictionary`.
pub fn decompress_with_dictionary(
    data: &[u8],
    dictionary: &[u8],
    limit: u64,
) -> Result<Vec<u8>, CompressFailure> {
    if dictionary.is_empty() {
        return Err(argument("the zstd dictionary is empty"));
    }
    let dictionary = Dictionary::parse(dictionary)?;
    decode::decompress(data, limit, Some(&dictionary), DEFAULT_MAX_WINDOW_LOG)
}

/// Decompresses with a window limit of `1 << max_window_log` instead of the default.
pub fn decompress_window(
    data: &[u8],
    limit: u64,
    max_window_log: u32,
) -> Result<Vec<u8>, CompressFailure> {
    decode::decompress(data, limit, None, max_window_log)
}

/// Compresses `data` as one frame cut into independently compressed jobs that `run` executes.
/// The bytes depend on `level` and `data` only, never on how `run` schedules the jobs.
pub fn compress_parallel(data: &[u8], level: i32, run: &encode::JobRunner) -> Vec<u8> {
    encode::compress_jobs(data, level, false, run)
}

/// Trains a dictionary of about `size` bytes from `samples`.
pub fn train_dictionary(samples: &[&[u8]], size: usize) -> Result<Vec<u8>, CompressFailure> {
    encode::train::train(samples, size)
}

/// Runs jobs one after another.
pub fn run_sequential(count: usize, job: encode::JobFn<'_>) -> Vec<Vec<u8>> {
    (0..count).map(job).collect()
}

/// Runs jobs on up to `workers` threads, taking the next job as a thread frees up.
pub fn run_threaded(workers: usize, count: usize, job: encode::JobFn<'_>) -> Vec<Vec<u8>> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;
    let workers = workers.clamp(1, count.max(1));
    if workers == 1 {
        return run_sequential(count, job);
    }
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<Option<Vec<u8>>>> = Mutex::new(vec![None; count]);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, Ordering::Relaxed);
                if n >= count {
                    break;
                }
                let piece = job(n);
                results.lock().expect("no worker panics while holding it")[n] = Some(piece);
            });
        }
    });
    results
        .into_inner()
        .expect("no worker panics while holding it")
        .into_iter()
        .map(|piece| piece.expect("every job ran"))
        .collect()
}

/// Decompresses the frames read from `reader`, handing the output to `sink` as it is produced
/// and keeping only a window of it, so memory stays bounded by the window whatever the size of
/// the output. At most `limit` bytes are produced. The second value is the reader's own error
/// when reading failed, which the failure then reports as `E_COMPRESS_IO`.
pub fn decompress_stream<R: std::io::Read>(
    reader: R,
    limit: u64,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), CompressFailure>,
) -> (Result<u64, CompressFailure>, Option<std::io::Error>) {
    let mut input = decode::ReadInput::new(reader);
    let options = decode::DecodeOptions {
        limit,
        max_window_log: DEFAULT_MAX_WINDOW_LOG,
        dictionary: None,
    };
    let mut out = decode::Out::new();
    let result = decode::decode_frames(&mut input, &options, Some(sink), 0, &mut out);
    (result, input.io_error.take())
}

/// Pieces of input handed to the streaming encoder at a time.
pub const STREAM_PIECE: usize = 1 << 20;

/// Compresses `size` bytes read from `reader` into `writer` as one frame at `level`, through a
/// sliding window. The bytes are the same as `compress` makes of the whole input. Returns the
/// number of bytes written, or an I/O error naming which side failed.
pub fn compress_stream<R: std::io::Read, W: std::io::Write>(
    mut reader: R,
    size: u64,
    level: i32,
    mut writer: W,
) -> Result<u64, StreamError> {
    let cp = encode::params::cparams_for(level, Some(size), 0);
    let mut encoder = encode::stream::StreamEncoder::new(cp, size, false);
    let mut piece = vec![0u8; STREAM_PIECE];
    let mut out = Vec::new();
    let mut remaining = size;
    let mut written = 0u64;
    while remaining > 0 {
        let want = remaining.min(piece.len() as u64) as usize;
        let mut filled = 0;
        while filled < want {
            match reader.read(&mut piece[filled..want]) {
                Ok(0) => return Err(StreamError::Shrank),
                Ok(count) => filled += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(StreamError::Read(error)),
            }
        }
        remaining -= want as u64;
        out.clear();
        encoder.push(&piece[..want], &mut out);
        writer.write_all(&out).map_err(StreamError::Write)?;
        written += out.len() as u64;
    }
    out.clear();
    encoder.finish(&mut out);
    writer.write_all(&out).map_err(StreamError::Write)?;
    written += out.len() as u64;
    Ok(written)
}

/// Why a streamed compression stopped.
#[derive(Debug)]
pub enum StreamError {
    Read(std::io::Error),
    Write(std::io::Error),
    /// The input ended before the size it was announced with.
    Shrank,
}
