//! The failure type the shared zstd decoder reports with (the same shape as `guion-vm-core`'s).

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompressFailure {
    pub code: &'static str,
    pub message: String,
}

impl std::fmt::Display for CompressFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

pub fn limit_failure(limit: u64) -> CompressFailure {
    failure(
        "E_COMPRESS_LIMIT",
        format!("decompressed output would exceed the ceiling of {limit} bytes"),
    )
}
