//! Gzip compression helpers for API responses.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiResponseCompression`.

use std::io::Write;

use flate2::Compression;
use flate2::write::GzEncoder;

use crate::PageSpeedError;

/// Default minimum response body size in bytes before compressing (1 KiB).
pub const DEFAULT_MIN_COMPRESSION_SIZE: usize = 1024;

/// Configuration for API response compression.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct CompressionConfig {
    /// Minimum body size in bytes to attempt compression (`api.min_compression_size`).
    pub min_size: usize,
    /// Include `X-Original-Size`, `X-Compressed-Size`, and `X-Compression-Savings` headers.
    pub show_metrics: bool,
    /// Skip compressing responses with status >= 400 (`api.skip_error_compression`).
    pub skip_error_compression: bool,
    /// Gzip compression level (`0..=9`, default `6`, matching PHP's `gzencode(..., 6)`).
    pub gzip_level: u32,
}

impl Default for CompressionConfig {
    fn default() -> Self {
        Self {
            min_size: DEFAULT_MIN_COMPRESSION_SIZE,
            show_metrics: false,
            skip_error_compression: false,
            gzip_level: 6,
        }
    }
}

/// Output of a successful gzip compression that reduced payload size.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct CompressedPayload {
    /// Compressed bytes.
    pub bytes: Vec<u8>,
    /// Original uncompressed size in bytes.
    pub original_size: usize,
    /// Compressed size in bytes.
    pub compressed_size: usize,
    /// Percentage reduction rounded to 2 decimal places.
    pub savings_percent: f64,
}

/// Returns `true` if `accept_encoding` permits `gzip` (and does not forbid it with `q=0`).
#[must_use]
pub fn accepts_gzip(accept_encoding: &str) -> bool {
    for part in accept_encoding.split(',') {
        let mut segments = part.split(';');
        let encoding = segments.next().unwrap_or_default().trim();
        if !encoding.eq_ignore_ascii_case("gzip") && encoding != "*" {
            continue;
        }
        let mut forbidden = false;
        for param in segments {
            let param = param.trim();
            if let Some(q_val) = param.strip_prefix("q=").or_else(|| param.strip_prefix("Q="))
                && let Ok(q) = q_val.trim().parse::<f32>()
                && q <= 0.0
            {
                forbidden = true;
            }
        }
        if !forbidden && encoding.eq_ignore_ascii_case("gzip") {
            return true;
        }
    }
    false
}

/// Compresses `data` with gzip if `data.len() >= config.min_size` and the compressed output is
/// strictly smaller than `data`.
///
/// Returns `Ok(None)` when the payload is smaller than `config.min_size` or compression does not
/// shrink it.
pub fn compress_gzip_if_smaller(
    data: &[u8],
    config: &CompressionConfig,
) -> Result<Option<CompressedPayload>, PageSpeedError> {
    if data.len() < config.min_size {
        return Ok(None);
    }

    let level = Compression::new(config.gzip_level.min(9));
    let mut encoder = GzEncoder::new(Vec::new(), level);
    encoder
        .write_all(data)
        .map_err(|e| PageSpeedError::CompressionFailed(e.to_string()))?;
    let compressed = encoder
        .finish()
        .map_err(|e| PageSpeedError::CompressionFailed(e.to_string()))?;

    if compressed.len() >= data.len() {
        return Ok(None);
    }

    let original_size = data.len();
    let compressed_size = compressed.len();
    let savings = ((1.0 - (compressed_size as f64 / original_size as f64)) * 10000.0).round() / 100.0;

    Ok(Some(CompressedPayload {
        bytes: compressed,
        original_size,
        compressed_size,
        savings_percent: savings,
    }))
}
