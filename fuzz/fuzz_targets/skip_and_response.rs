#![no_main]

use laravel_rust_page_speed_core::{is_html_eligible, should_skip_path};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() < 2 {
        return;
    }
    let status = u16::from_le_bytes([data[0], data[1]]) % 600;
    let rest = &data[2..];

    if let Ok(text) = std::str::from_utf8(rest) {
        let mut lines = text.lines();
        let path = lines.next().unwrap_or("/");
        let patterns: Vec<&str> = lines.take(16).collect();
        let _ = should_skip_path(path, &patterns);
    }

    let mut headers: Vec<(&[u8], &[u8])> = Vec::new();
    for chunk in rest.split(|&b| b == b'\n').take(32) {
        if let Some(pos) = chunk.iter().position(|&b| b == b':') {
            headers.push((&chunk[..pos], &chunk[pos + 1..]));
        }
    }
    let _ = is_html_eligible(status, headers);
});
