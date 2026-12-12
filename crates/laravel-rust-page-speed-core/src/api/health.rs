//! Pluggable API health check runner with short-lived result caching.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiHealthCheck`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Instant;

use serde::Serialize;

use crate::api::cache::now_secs;

/// Default health check result cache duration in seconds (`HEALTH_CACHE_TTL = 10`).
pub const DEFAULT_HEALTH_CACHE_TTL_SECS: u64 = 10;

/// Status of an individual health check probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum CheckStatus {
    /// Probe succeeded within threshold.
    Ok,
    /// Probe succeeded but exceeded latency threshold.
    Slow,
    /// Probe reported a non-fatal warning.
    Warning,
    /// Probe reached critical saturation.
    Critical,
    /// Probe failed.
    Error,
}

/// Result of a single named health check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckResult {
    /// Probe status.
    pub status: CheckStatus,
    /// Human-readable status summary.
    pub message: String,
    /// Optional probe latency formatted as milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_time: Option<String>,
}

/// Application metadata optionally embedded in [`HealthReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplicationInfo {
    /// Application name.
    pub name: String,
    /// Environment name (e.g. `production`, `local`).
    pub environment: String,
    /// Application version string.
    pub version: String,
}

/// JSON payload returned by the health check endpoint.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HealthReport {
    /// `"healthy"` or `"unhealthy"`.
    pub status: String,
    /// Unix epoch timestamp in seconds when evaluated.
    pub timestamp: u64,
    /// Individual check outcomes keyed by check name.
    pub checks: BTreeMap<String, CheckResult>,
    /// Total evaluation duration formatted as milliseconds.
    pub response_time: String,
    /// Whether this report was served from the short-lived cache.
    pub from_cache: bool,
    /// Optional application metadata.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub application: Option<ApplicationInfo>,
    /// HTTP status code (`200` when healthy, `503` when unhealthy).
    pub status_code: u16,
}

/// Configuration for [`HealthChecker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct HealthCheckConfig {
    /// Endpoint path intercepted by the middleware (`api.health.endpoint`, default `"/health"`).
    pub endpoint: String,
    /// Cache results for `cache_ttl_secs` (`api.health.cache_results`, default `true`).
    pub cache_results: bool,
    /// Cache TTL in seconds (default `10`).
    pub cache_ttl_secs: u64,
    /// Include `application` metadata (`api.health.include_app_info`, default `true`).
    pub include_app_info: bool,
    /// Application metadata included when `include_app_info` is `true`.
    pub application: ApplicationInfo,
}

impl Default for HealthCheckConfig {
    fn default() -> Self {
        Self {
            endpoint: "/health".to_owned(),
            cache_results: true,
            cache_ttl_secs: DEFAULT_HEALTH_CACHE_TTL_SECS,
            include_app_info: true,
            application: ApplicationInfo {
                name: "laravel-rust".to_owned(),
                environment: "production".to_owned(),
                version: "1.0.0".to_owned(),
            },
        }
    }
}

/// Type alias for a synchronous health probe closure.
pub type HealthProbe = Arc<dyn Fn() -> CheckResult + Send + Sync>;

struct CachedHealth {
    report: HealthReport,
    expires_at_secs: u64,
}

/// Pluggable health check runner.
#[derive(Clone)]
pub struct HealthChecker {
    config: HealthCheckConfig,
    probes: Arc<Vec<(String, HealthProbe)>>,
    cache: Arc<Mutex<Option<CachedHealth>>>,
}

impl HealthChecker {
    /// Creates a new [`HealthChecker`] with `config` and no probes registered yet.
    #[must_use]
    pub fn new(config: HealthCheckConfig) -> Self {
        Self {
            config,
            probes: Arc::new(Vec::new()),
            cache: Arc::new(Mutex::new(None)),
        }
    }

    /// Registers a named probe and returns an updated [`HealthChecker`].
    #[must_use]
    pub fn with_probe(
        mut self,
        name: impl Into<String>,
        probe: impl Fn() -> CheckResult + Send + Sync + 'static,
    ) -> Self {
        let mut list = (*self.probes).clone();
        list.push((name.into(), Arc::new(probe)));
        self.probes = Arc::new(list);
        self
    }

    /// Returns the configuration.
    #[must_use]
    pub fn config(&self) -> &HealthCheckConfig {
        &self.config
    }

    /// Returns `true` if `path` matches the configured health check endpoint.
    #[must_use]
    pub fn matches_endpoint(&self, path: &str) -> bool {
        path.trim_matches('/') == self.config.endpoint.trim_matches('/')
    }

    /// Evaluates all registered probes (or returns a fresh cached report) and returns a
    /// [`HealthReport`].
    #[must_use]
    pub fn run(&self) -> HealthReport {
        let now = now_secs();
        if self.config.cache_results {
            let guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(cached) = guard.as_ref()
                && cached.expires_at_secs > now
            {
                let mut report = cached.report.clone();
                report.from_cache = true;
                return report;
            }
        }

        let started = Instant::now();
        let mut checks = BTreeMap::new();
        for (name, probe) in self.probes.iter() {
            checks.insert(name.clone(), probe());
        }

        let healthy = !checks
            .values()
            .any(|res| matches!(res.status, CheckStatus::Error | CheckStatus::Critical));
        let status_code = if healthy { 200 } else { 503 };
        let elapsed_ms = (started.elapsed().as_secs_f64() * 100_000.0).round() / 100.0;

        let report = HealthReport {
            status: if healthy { "healthy" } else { "unhealthy" }.to_owned(),
            timestamp: now,
            checks,
            response_time: format!("{elapsed_ms}ms"),
            from_cache: false,
            application: self
                .config
                .include_app_info
                .then(|| self.config.application.clone()),
            status_code,
        };

        if self.config.cache_results {
            let mut guard = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            *guard = Some(CachedHealth {
                report: report.clone(),
                expires_at_secs: now.saturating_add(self.config.cache_ttl_secs),
            });
        }

        report
    }
}
