//! `InsertDNSPrefetch` HTML transform.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\InsertDNSPrefetch`.

use std::collections::HashSet;

use url::Url;

use crate::scanner::{self, Token};
use crate::{Limits, PageSpeedError};

/// Scans external `http://` and `https://` hosts from HTML resource tags and injects
/// `<link rel="dns-prefetch" href="//host">` tags inside `<head>`.
///
/// Equivalent to `InsertDNSPrefetch::apply($buffer)` in PHP, with strict URL and host validation:
/// - inspects `src` and `href` on `<link>`, `<img>`, `<a>`, `<iframe>`, `<video>`, `<audio>`,
///   `<source>`, and `src` on `<script>` start tags only;
/// - ignores URLs inside `<script>`, `<style>`, JSON-LD blocks, comments, and text nodes;
/// - validates hosts using strict RFC URL parsing and rejects userinfo, whitespace, quotes, angle
///   brackets, and control characters;
/// - deduplicates hosts in order and injects right after the first real `<head...>` start tag.
pub fn insert_dns_prefetch(html: &str) -> Result<String, PageSpeedError> {
    insert_dns_prefetch_with_limits(html, &Limits::default())
}

/// Runs [`insert_dns_prefetch`] with explicit [`Limits`].
pub fn insert_dns_prefetch_with_limits(html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
    limits.check_len(html.len())?;

    let tokens = scanner::scan(html);

    // Find the first real `<head...>` start tag.
    let head_open_end = tokens.iter().find_map(|tok| match tok {
        Token::StartTag { span, name_span, .. } if html[name_span.clone()].eq_ignore_ascii_case("head") => {
            Some(span.end)
        }
        _ => None,
    });
    let Some(head_open_end) = head_open_end else {
        return Ok(html.to_owned());
    };

    let mut seen: HashSet<String> = HashSet::new();
    let mut hosts: Vec<String> = Vec::new();

    for tok in &tokens {
        let Token::StartTag { name_span, attrs, .. } = tok else {
            continue;
        };

        let tag = &html[name_span.clone()];
        let is_resource_tag = tag.eq_ignore_ascii_case("link")
            || tag.eq_ignore_ascii_case("img")
            || tag.eq_ignore_ascii_case("a")
            || tag.eq_ignore_ascii_case("iframe")
            || tag.eq_ignore_ascii_case("video")
            || tag.eq_ignore_ascii_case("audio")
            || tag.eq_ignore_ascii_case("source");
        let is_script_tag = tag.eq_ignore_ascii_case("script");

        if !is_resource_tag && !is_script_tag {
            continue;
        }

        for attr in attrs {
            let attr_name = &html[attr.name_span.clone()];
            let is_target_attr = if is_script_tag {
                attr_name.eq_ignore_ascii_case("src")
            } else {
                attr_name.eq_ignore_ascii_case("src") || attr_name.eq_ignore_ascii_case("href")
            };
            if !is_target_attr {
                continue;
            }
            let Some(val) = &attr.value else {
                continue;
            };
            let raw_url = html[val.value_span.clone()].trim();
            if let Some(host) = extract_safe_external_host(raw_url)
                && seen.insert(host.clone())
            {
                hosts.push(host);
            }
        }
    }

    if hosts.is_empty() {
        return Ok(html.to_owned());
    }

    let mut injection = String::new();
    for host in &hosts {
        injection.push_str("\n<link rel=\"dns-prefetch\" href=\"//");
        injection.push_str(host);
        injection.push_str("\">");
    }

    let mut out = String::with_capacity(html.len() + injection.len());
    out.push_str(&html[..head_open_end]);
    out.push_str(&injection);
    out.push_str(&html[head_open_end..]);
    Ok(out)
}

fn extract_safe_external_host(raw: &str) -> Option<String> {
    if raw.len() < 8 {
        return None;
    }
    let starts_http = raw.as_bytes()[..7].eq_ignore_ascii_case(b"http://")
        || (raw.len() >= 8 && raw.as_bytes()[..8].eq_ignore_ascii_case(b"https://"));
    if !starts_http {
        return None;
    }

    let parsed = Url::parse(raw).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    // Reject URLs carrying credentials/userinfo so they are never reflected into `<link>`.
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }

    let host = parsed.host_str()?;
    if host.is_empty() || host.len() > 253 {
        return None;
    }

    // Strict character allowlist: ASCII DNS hostnames, IPv4, or bracketed IPv6 only.
    if !host
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b':' | b'[' | b']'))
    {
        return None;
    }

    Some(host.to_ascii_lowercase())
}
