use thiserror::Error;

/// Unified error type for Ocula core and decoder crates.
#[derive(Debug, Error)]
pub enum OculaError {
    #[error("unsupported or unrecognized image format")]
    UnsupportedFormat,

    #[error("invalid header: {0}")]
    InvalidHeader(&'static str),

    #[error("invalid data: {0}")]
    InvalidData(String),

    #[error("image dimensions must be non-zero, got {width}x{height}")]
    ZeroDimensions { width: u32, height: u32 },

    #[error("image dimensions {width}x{height} exceed limit of {max_dimension}px")]
    DimensionsExceeded {
        width: u32,
        height: u32,
        max_dimension: u32,
    },

    #[error("buffer size {requested_bytes} bytes exceeds limit of {max_bytes} bytes")]
    MemoryLimitExceeded {
        requested_bytes: u64,
        max_bytes: u64,
    },

    #[error("failed to allocate {requested_bytes} bytes")]
    AllocationFailed { requested_bytes: usize },

    #[error("{format} decode failed: {message}")]
    DecodeFailed {
        format: &'static str,
        message: String,
    },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("decode operation timed out after {timeout_ms} ms")]
    Timeout { timeout_ms: u64 },

    #[error("decoder panicked unexpectedly")]
    InternalPanic,
}

pub type Result<T> = std::result::Result<T, OculaError>;
