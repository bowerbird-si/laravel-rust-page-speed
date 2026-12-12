//! API security headers builder.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiSecurityHeaders`.

/// Configuration for [`security_headers_for`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ApiSecurityHeadersConfig {
    /// Value for `Referrer-Policy` (`laravel-page-speed.api.referrer_policy`).
    pub referrer_policy: String,
    /// `max-age` in seconds for `Strict-Transport-Security` (`laravel-page-speed.api.hsts_max_age`).
    pub hsts_max_age: u64,
    /// Append `; includeSubDomains` to HSTS (`laravel-page-speed.api.hsts_include_subdomains`).
    pub hsts_include_subdomains: bool,
    /// Value for `Content-Security-Policy` (`laravel-page-speed.api.content_security_policy`).
    pub content_security_policy: String,
    /// Value for `Permissions-Policy` (`laravel-page-speed.api.permissions_policy`).
    pub permissions_policy: String,
}

impl Default for ApiSecurityHeadersConfig {
    fn default() -> Self {
        Self {
            referrer_policy: "strict-origin-when-cross-origin".to_owned(),
            hsts_max_age: 31_536_000,
            hsts_include_subdomains: false,
            content_security_policy: "default-src 'none'; frame-ancestors 'none'".to_owned(),
            permissions_policy: "geolocation=(), microphone=(), camera=()".to_owned(),
        }
    }
}

/// Builds the default API security header pairs for an HTTP or HTTPS request.
///
/// Equivalent to `ApiSecurityHeaders::addSecurityHeaders($request, $response)` in PHP. Callers
/// should only insert headers not already present on the response.
#[must_use]
pub fn security_headers_for(
    is_https: bool,
    config: &ApiSecurityHeadersConfig,
) -> Vec<(&'static str, String)> {
    let mut headers = Vec::with_capacity(7);
    headers.push(("X-Content-Type-Options", "nosniff".to_owned()));
    headers.push(("X-Frame-Options", "DENY".to_owned()));
    headers.push(("X-XSS-Protection", "0".to_owned()));
    headers.push(("Referrer-Policy", config.referrer_policy.clone()));

    if is_https {
        let hsts = if config.hsts_include_subdomains {
            format!("max-age={}; includeSubDomains", config.hsts_max_age)
        } else {
            format!("max-age={}", config.hsts_max_age)
        };
        headers.push(("Strict-Transport-Security", hsts));
    }

    headers.push(("Content-Security-Policy", config.content_security_policy.clone()));
    headers.push(("Permissions-Policy", config.permissions_policy.clone()));
    headers
}
