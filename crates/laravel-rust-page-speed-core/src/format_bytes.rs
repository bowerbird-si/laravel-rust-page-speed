//! Human-readable byte size formatting.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Traits\FormatsBytes`.

const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];

/// Formats a byte count into a human-readable string (`B`, `KB`, `MB`, `GB`, `TB`).
///
/// Equivalent to `FormatsBytes::formatBytes($bytes)` in PHP: uses base 1024 and rounds to at most
/// two decimal places, omitting trailing zeroes.
///
/// ```
/// use laravel_rust_page_speed_core::format_bytes;
///
/// assert_eq!(format_bytes(0), "0 B");
/// assert_eq!(format_bytes(1024), "1 KB");
/// assert_eq!(format_bytes(1536), "1.5 KB");
/// assert_eq!(format_bytes(1_048_576), "1 MB");
/// ```
#[must_use]
pub fn format_bytes(bytes: u64) -> String {
    if bytes == 0 {
        return "0 B".to_owned();
    }

    let mut pow: usize = 0;
    let mut threshold: u64 = 1024;
    while pow + 1 < UNITS.len() && bytes >= threshold {
        pow += 1;
        match threshold.checked_mul(1024) {
            Some(next) => threshold = next,
            None => break,
        }
    }

    let divisor = (1u64 << (10 * pow)) as f64;
    let value = (bytes as f64) / divisor;
    let rounded = (value * 100.0).round() / 100.0;

    let formatted = format!("{rounded:.2}");
    let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');

    format!("{trimmed} {}", UNITS[pow])
}
