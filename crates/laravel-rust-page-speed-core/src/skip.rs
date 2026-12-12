//! Route skip-pattern matching.
//!
//! Matches the `laravel-page-speed.skip` configuration and Laravel's `$request->is()` wildcard
//! matching semantics.

/// Default route and file extension patterns skipped by the middleware.
///
/// Matches the 35 default entries in PHP's `config/laravel-page-speed.php` `skip` array:
/// 5 development/debug tool paths plus 30 binary/document extensions.
pub const DEFAULT_SKIP_PATTERNS: &[&str] = &[
    "_debugbar/*",
    "horizon/*",
    "_ignition/*",
    "clockwork/*",
    "telescope/*",
    "*.xml",
    "*.less",
    "*.pdf",
    "*.doc",
    "*.txt",
    "*.ico",
    "*.rss",
    "*.zip",
    "*.mp3",
    "*.rar",
    "*.exe",
    "*.wmv",
    "*.avi",
    "*.ppt",
    "*.mpg",
    "*.mpeg",
    "*.tif",
    "*.wav",
    "*.mov",
    "*.psd",
    "*.ai",
    "*.xls",
    "*.mp4",
    "*.m4a",
    "*.swf",
    "*.dat",
    "*.dmg",
    "*.iso",
    "*.flv",
    "*.m4v",
    "*.torrent",
];

/// Returns the default skip patterns as owned strings.
#[must_use]
pub fn default_skip_patterns() -> Vec<String> {
    DEFAULT_SKIP_PATTERNS.iter().map(|s| (*s).to_owned()).collect()
}

/// Returns `true` if `path` matches any wildcard pattern in `patterns`.
///
/// Matches Laravel's `$request->is($pattern)` semantics: percent-decodes `path` once, strips
/// leading and trailing `/` (`/` stands for the root path), and matches `*` as a zero-or-more
/// wildcard in linear time.
#[must_use]
pub fn should_skip_path<S: AsRef<str>>(path: &str, patterns: &[S]) -> bool {
    let Some(decoded) = percent_decode_once(path) else {
        return false;
    };
    let trimmed = decoded.trim_matches('/');
    let normalized = if trimmed.is_empty() { "/" } else { trimmed };

    patterns
        .iter()
        .any(|pattern| wildcard_match(pattern.as_ref(), normalized))
}

fn percent_decode_once(path: &str) -> Option<String> {
    fn hex_val(b: u8) -> Option<u8> {
        match b {
            b'0'..=b'9' => Some(b - b'0'),
            b'a'..=b'f' => Some(b - b'a' + 10),
            b'A'..=b'F' => Some(b - b'A' + 10),
            _ => None,
        }
    }

    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && let (Some(&hi), Some(&lo)) = (bytes.get(i + 1), bytes.get(i + 2))
            && let (Some(h), Some(l)) = (hex_val(hi), hex_val(lo))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8(out).ok()
}

/// Linear-time wildcard matching (`*` matches any sequence of bytes, case-sensitive).
fn wildcard_match(pattern: &str, value: &str) -> bool {
    if pattern == "*" || pattern == value {
        return true;
    }

    let mut pieces = pattern.split('*');
    let first = pieces.next().unwrap_or_default();
    let Some(mut rest) = value.strip_prefix(first) else {
        return false;
    };

    let mut current = pieces.next();
    while let Some(piece) = current {
        match pieces.next() {
            None => return rest.ends_with(piece),
            Some(next) => match rest.split_once(piece) {
                Some((_, after)) => {
                    rest = after;
                    current = Some(next);
                }
                None => return false,
            },
        }
    }

    rest.is_empty()
}
