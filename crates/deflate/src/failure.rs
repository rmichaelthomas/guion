//! The typed failure every compression operation reports, and the note that a ceiling was reached.

use std::fmt;
use std::io;

/// A typed failure of a compression or tar operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressFailure {
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for CompressFailure {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for CompressFailure {}

pub fn failure(code: &'static str, message: impl Into<String>) -> CompressFailure {
    CompressFailure {
        code,
        message: message.into(),
    }
}

thread_local! {
    static CEILING_REACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a decompression on this thread stopped at its ceiling since the last call, which clears
/// it. A run's ceiling is cut by the memory it has left, so a host that reruns work refused for
/// memory asks this as well as the allocation pool.
pub fn take_ceiling_reached() -> bool {
    CEILING_REACHED.with(|reached| reached.replace(false))
}

pub fn limit_failure(limit: u64) -> CompressFailure {
    CEILING_REACHED.with(|reached| reached.set(true));
    failure(
        "E_COMPRESS_LIMIT",
        format!("decompressed output would exceed the ceiling of {limit} bytes"),
    )
}

/// Finds a [`CompressFailure`] in an I/O error or anything it wraps.
pub fn failure_in(error: &io::Error) -> Option<CompressFailure> {
    let mut current: Option<&(dyn std::error::Error + 'static)> =
        error.get_ref().map(|inner| inner as _);
    while let Some(candidate) = current {
        if let Some(found) = candidate.downcast_ref::<CompressFailure>() {
            return Some(found.clone());
        }
        // `io::Error::source` skips its own payload, so look inside nested I/O errors directly.
        current = match candidate.downcast_ref::<io::Error>() {
            Some(inner) => inner.get_ref().map(|payload| payload as _),
            None => candidate.source(),
        };
    }
    None
}

/// Classifies an I/O error met while reading compressed input.
pub fn inflate_failure(error: &io::Error, what: &str) -> CompressFailure {
    if let Some(found) = failure_in(error) {
        return found;
    }
    match error.kind() {
        io::ErrorKind::UnexpectedEof => failure(
            "E_COMPRESS_TRUNCATED",
            format!("the {what} data ends before the stream is complete"),
        ),
        io::ErrorKind::InvalidInput | io::ErrorKind::InvalidData => failure(
            "E_COMPRESS_CORRUPT",
            format!("the {what} data is not valid: {error}"),
        ),
        _ => failure(
            "E_COMPRESS_CORRUPT",
            format!("the {what} data could not be read: {error}"),
        ),
    }
}
