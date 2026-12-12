//! Circuit breaker state machine for API endpoints.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiCircuitBreaker`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use crate::api::cache::now_secs;

/// Circuit breaker states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CircuitState {
    /// Requests flow normally.
    Closed,
    /// Requests fail fast with a fallback response.
    Open,
    /// One probe request is allowed to test recovery.
    HalfOpen,
}

impl CircuitState {
    /// Header string representation (`"closed"`, `"open"`, `"half_open"`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Closed => "closed",
            Self::Open => "open",
            Self::HalfOpen => "half_open",
        }
    }
}

/// Scope used to partition circuit breaker identifiers (`api.circuit_breaker.scope`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CircuitScope {
    /// Full HTTP method and path (`METHOD:path`).
    #[default]
    Endpoint,
    /// Named route if available, else path.
    Route,
    /// First path segment (`root` for `/`).
    Path,
}

impl CircuitScope {
    /// Parses a scope name (`"endpoint"`, `"route"`, `"path"`, case-insensitive).
    #[must_use]
    pub fn from_config_str(value: &str) -> Self {
        if value.eq_ignore_ascii_case("route") {
            Self::Route
        } else if value.eq_ignore_ascii_case("path") {
            Self::Path
        } else {
            Self::Endpoint
        }
    }
}

/// Configuration for [`CircuitBreaker`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CircuitBreakerConfig {
    /// Enable the circuit breaker (`api.circuit_breaker.enabled`, default `false`).
    pub enabled: bool,
    /// Consecutive failures before opening (`api.circuit_breaker.failure_threshold`, default `5`).
    pub failure_threshold: u32,
    /// Seconds before an open circuit transitions to half-open (`api.circuit_breaker.timeout`, default `60`).
    pub timeout_seconds: u64,
    /// Circuit identifier scope (`api.circuit_breaker.scope`, default `Endpoint`).
    pub scope: CircuitScope,
    /// Response duration in milliseconds treated as failure (`api.circuit_breaker.slow_threshold_ms`, default `5000`).
    pub slow_threshold_ms: u64,
    /// HTTP status codes treated as failures (`api.circuit_breaker.error_codes`, default `[500, 502, 503, 504]`).
    pub error_codes: Vec<u16>,
    /// HTTP status code returned when the circuit is open (`api.circuit_breaker.fallback_status_code`, default `503`).
    pub fallback_status_code: u16,
    /// Maximum number of distinct circuit entries tracked in memory (default `1024`).
    pub max_circuits: usize,
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            failure_threshold: 5,
            timeout_seconds: 60,
            scope: CircuitScope::Endpoint,
            slow_threshold_ms: 5000,
            error_codes: vec![500, 502, 503, 504],
            fallback_status_code: 503,
            max_circuits: 1024,
        }
    }
}

/// Snapshot of a circuit's current state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitSnapshot {
    /// Current state.
    pub state: CircuitState,
    /// Accumulated failures.
    pub failures: u32,
    /// Unix epoch timestamp when opened, if open or half-open.
    pub opened_at_secs: Option<u64>,
    /// Remaining seconds until half-open retry when open.
    pub retry_after_secs: u64,
}

#[derive(Debug, Clone)]
struct CircuitEntry {
    state: CircuitState,
    failures: u32,
    opened_at_secs: Option<u64>,
    last_touched_secs: u64,
}

/// Thread-safe, bounded circuit breaker store.
#[derive(Clone)]
pub struct CircuitBreaker {
    inner: Arc<Mutex<HashMap<String, CircuitEntry>>>,
    config: CircuitBreakerConfig,
}

impl CircuitBreaker {
    /// Creates a new [`CircuitBreaker`] with `config`.
    #[must_use]
    pub fn new(config: CircuitBreakerConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            config,
        }
    }

    /// Returns the configuration.
    #[must_use]
    pub fn config(&self) -> &CircuitBreakerConfig {
        &self.config
    }

    /// Computes the circuit identifier for a request according to [`CircuitScope`].
    #[must_use]
    pub fn circuit_id(&self, method: &str, path: &str, route_name: Option<&str>) -> String {
        let trimmed = path.trim_matches('/');
        match self.config.scope {
            CircuitScope::Route => route_name.unwrap_or(trimmed).to_owned(),
            CircuitScope::Path => trimmed
                .split('/')
                .find(|s| !s.is_empty())
                .unwrap_or("root")
                .to_owned(),
            CircuitScope::Endpoint => format!("{method}:{trimmed}"),
        }
    }

    /// Evaluates and returns the current state for `circuit_id` at `now_secs_override` (or current
    /// wall clock when `None`).
    #[must_use]
    pub fn evaluate(&self, circuit_id: &str, now_secs_override: Option<u64>) -> CircuitSnapshot {
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = guard.get_mut(circuit_id) else {
            return CircuitSnapshot {
                state: CircuitState::Closed,
                failures: 0,
                opened_at_secs: None,
                retry_after_secs: 0,
            };
        };

        entry.last_touched_secs = now;
        if entry.state == CircuitState::Open
            && let Some(opened_at) = entry.opened_at_secs
        {
            let elapsed = now.saturating_sub(opened_at);
            if elapsed >= self.config.timeout_seconds {
                entry.state = CircuitState::HalfOpen;
            } else {
                return CircuitSnapshot {
                    state: CircuitState::Open,
                    failures: entry.failures,
                    opened_at_secs: Some(opened_at),
                    retry_after_secs: self.config.timeout_seconds.saturating_sub(elapsed),
                };
            }
        }

        CircuitSnapshot {
            state: entry.state,
            failures: entry.failures,
            opened_at_secs: entry.opened_at_secs,
            retry_after_secs: 0,
        }
    }

    /// Returns `true` if `status` or `elapsed_ms` counts as a failure under this configuration.
    #[must_use]
    pub fn is_failure(&self, status: u16, elapsed_ms: u64) -> bool {
        self.config.error_codes.contains(&status) || elapsed_ms > self.config.slow_threshold_ms
    }

    /// Records a failure for `circuit_id` and opens the circuit when the threshold is reached (or
    /// immediately if `was_half_open` is `true`).
    pub fn record_failure(&self, circuit_id: &str, was_half_open: bool, now_secs_override: Option<u64>) {
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        self.evict_if_full(&mut guard, circuit_id);

        let entry = guard.entry(circuit_id.to_owned()).or_insert(CircuitEntry {
            state: CircuitState::Closed,
            failures: 0,
            opened_at_secs: None,
            last_touched_secs: now,
        });

        entry.last_touched_secs = now;
        entry.failures = entry.failures.saturating_add(1);
        if was_half_open || entry.failures >= self.config.failure_threshold.max(1) {
            entry.state = CircuitState::Open;
            entry.opened_at_secs = Some(now);
        }
    }

    /// Records a successful response for `circuit_id`, closing a half-open circuit or decrementing
    /// the failure count on a closed circuit.
    pub fn record_success(&self, circuit_id: &str, was_half_open: bool, now_secs_override: Option<u64>) {
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = guard.get_mut(circuit_id) {
            entry.last_touched_secs = now;
            if was_half_open {
                entry.state = CircuitState::Closed;
                entry.failures = 0;
                entry.opened_at_secs = None;
            } else {
                entry.failures = entry.failures.saturating_sub(1);
            }
        }
    }

    /// Builds the default JSON fallback payload when the circuit is open.
    #[must_use]
    pub fn fallback_json(&self, snapshot: &CircuitSnapshot) -> serde_json::Value {
        serde_json::json!({
            "error": "Service Temporarily Unavailable",
            "message": "The service is currently experiencing issues. Please try again later.",
            "circuit_breaker": {
                "state": snapshot.state.as_str(),
                "opened_at": snapshot.opened_at_secs,
                "retry_after": snapshot.retry_after_secs,
            }
        })
    }

    fn evict_if_full(&self, map: &mut HashMap<String, CircuitEntry>, incoming: &str) {
        let cap = self.config.max_circuits.max(1);
        if map.len() >= cap
            && !map.contains_key(incoming)
            && let Some(oldest) = map
                .iter()
                .min_by_key(|(_, e)| e.last_touched_secs)
                .map(|(k, _)| k.clone())
        {
            map.remove(&oldest);
        }
    }
}
