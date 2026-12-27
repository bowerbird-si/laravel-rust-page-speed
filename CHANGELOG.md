# Changelog

All notable changes to this package. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow the package standards'
versioning rules: while the version is `0.x`, a minor release may break, a patch never does.

## [Unreleased]

## [0.4.0] - 2026-12-27

Requires `laravel-rust` 0.7 (was 0.5).

### Changed

- **Breaking:** requires `laravel-rust` 0.7 (was 0.5).

### Migration from 0.3
Update your dependencies in `Cargo.toml`.
Before:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-page-speed = "0.3"
```

After:

```toml
[dependencies]
laravel-rust = "0.7"
laravel-rust-page-speed = "0.4"
```

If you use only `laravel-rust-page-speed-core`, update it to `"0.4"`. The core crate remains independent of Laravel.

## [0.3.0] - 2026-12-23

Requires `laravel-rust` 0.5 (was 0.4).

### Changed

- **Breaking:** requires `laravel-rust` 0.5 (was 0.4).

### Added

- A Discord community badge, a "Questions and help" contact in the issue chooser and `SUPPORT.md`.

### Fixed

- The install commands and requirement lines in the README and the guides name the current versions, and the README no longer says the package is unreleased.

### Migration from 0.2

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-page-speed = "0.2"
```

After:

```toml
[dependencies]
laravel-rust = "0.5"
laravel-rust-page-speed = "0.3"
```

If you use only `laravel-rust-page-speed-core`, update it to `"0.3"`. The core crate remains independent of Laravel.

## [0.2.0] - 2026-12-17

Requires `laravel-rust` 0.4 (was 0.3).

### Changed

- **Breaking:** requires `laravel-rust` 0.4 (was 0.3).

### Migration from 0.1

Update your dependencies in `Cargo.toml`.

Before:

```toml
[dependencies]
laravel-rust = "0.3"
laravel-rust-page-speed = "0.1"
```

After:

```toml
[dependencies]
laravel-rust = "0.4"
laravel-rust-page-speed = "0.2"
```

If you use only `laravel-rust-page-speed-core`, update it to `"0.2"`. The core crate remains independent of Laravel.

## [0.1.1] - 2026-12-13

### Fixed

- Replay cached API response header values byte for byte and omit hop-by-hop fields named by `Connection`.
- Apply RFC 9110 weak ETag comparison to raw header values, including non-ASCII opaque tag bytes.
  Require the wildcard to be the entire combined `If-None-Match` field.

### Documentation

- Describe bounded body polling, replay and read errors, and document how to limit information in public health checks.
- Link the README differences from PHP to the migration guide.

## [0.1.0] - 2026-12-12

### Added

- `laravel-rust-page-speed-core`: framework-free, linear-time HTML optimization transforms (`inline_css`, `elide_attributes`, `insert_dns_prefetch`, `remove_comments`, `trim_urls`, `remove_quotes`, `collapse_whitespace`, `defer_javascript`), composable `Pipeline`, wildcard route skip matching, HTTP response/CSP eligibility checks, lossless `minify_json`, RFC 9110 `compute_etag`/`etag_matches`, `security_headers_for`, gzip compression helper, bounded `ResponseCache` with dynamic path tagging, generation-fenced `CircuitBreaker`, and pluggable `HealthChecker`.
- `laravel-rust-page-speed`: Laravel for Rust 0.3 adapter with `PageSpeedServiceProvider`, `PageSpeedConfig`, `SkipPageSpeed`, `QueryCount`, `CacheUserId`, `RouteName`, `PageSpeedPipeline`, all 8 HTML middlewares, all 8 API middlewares, and bounded stream-safe response body replay.
- Conformance test suite backed by 88 PHP v4.4.4 fixtures, security and linear-time regression tests, fuzz targets with seed corpora, and full user documentation.
