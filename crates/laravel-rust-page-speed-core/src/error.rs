//! Error types for `laravel-rust-page-speed-core`.

use thiserror::Error;

/// Errors returned by HTML transforms and API helpers.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageSpeedError {
    /// Input exceeded the configured maximum byte length (`Limits::max_input_bytes`).
    #[error("input size ({actual} bytes) exceeds maximum allowed ({max} bytes)")]
    InputTooLarge {
        /// Actual input length in bytes.
        actual: usize,
        /// Configured maximum input length in bytes.
        max: usize,
    },

    /// Compression failed while encoding a response body.
    #[error("compression failed: {0}")]
    CompressionFailed(String),

    /// Configuration values were outside valid bounds.
    #[error("invalid configuration: {0}")]
    InvalidConfiguration(String),
}
