//! Input size limits for HTML transforms and API helpers.

use crate::PageSpeedError;

/// Default maximum input size in bytes (2 MiB).
pub const DEFAULT_MAX_INPUT_BYTES: usize = 2 * 1024 * 1024;

/// Size and work limits enforced by transforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Limits {
    /// Maximum allowed input buffer size in bytes.
    pub max_input_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
        }
    }
}

impl Limits {
    /// Creates a new [`Limits`] with the given maximum input size in bytes.
    #[must_use]
    pub const fn new(max_input_bytes: usize) -> Self {
        Self { max_input_bytes }
    }

    /// Checks that `len` bytes does not exceed [`Self::max_input_bytes`].
    pub const fn check_len(&self, len: usize) -> Result<(), PageSpeedError> {
        if len > self.max_input_bytes {
            return Err(PageSpeedError::InputTooLarge {
                actual: len,
                max: self.max_input_bytes,
            });
        }
        Ok(())
    }
}
