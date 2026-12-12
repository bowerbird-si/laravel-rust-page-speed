//! Circuit breaker state machine for API endpoints.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Middleware\ApiCircuitBreaker`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// One exclusive probe request is allowed to test recovery.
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

/// Snapshot and admission token returned by [`CircuitBreaker::evaluate`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitSnapshot {
    /// Current state for this caller (`Open` rejects; `Closed` or `HalfOpen` admits).
    pub state: CircuitState,
    /// Accumulated failures.
    pub failures: u32,
    /// Unix epoch timestamp when opened, if open or half-open.
    pub opened_at_secs: Option<u64>,
    /// Remaining seconds until half-open retry when open.
    pub retry_after_secs: u64,
    /// Monotonic transition generation used to discard stale late completions.
    pub generation: u64,
}

#[derive(Debug, Clone)]
struct CircuitEntry {
    state: CircuitState,
    failures: u32,
    opened_at_secs: Option<u64>,
    last_touched_secs: u64,
    generation: u64,
    probe_in_flight: bool,
    probe_started_at_secs: Option<u64>,
}

/// Thread-safe, bounded circuit breaker store with exclusive half-open probing and globally
/// monotonic generation fencing against stale completions (including across entry eviction).
#[derive(Clone)]
pub struct CircuitBreaker {
    inner: Arc<Mutex<HashMap<String, CircuitEntry>>>,
    next_generation: Arc<AtomicU64>,
    config: CircuitBreakerConfig,
}

impl CircuitBreaker {
    /// Creates a new [`CircuitBreaker`] with `config`.
    #[must_use]
    pub fn new(config: CircuitBreakerConfig) -> Self {
        Self {
            inner: Arc::new(Mutex::new(HashMap::new())),
            next_generation: Arc::new(AtomicU64::new(1)),
            config,
        }
    }

    fn alloc_generation(&self) -> u64 {
        self.next_generation.fetch_add(1, Ordering::Relaxed)
    }

    /// Returns the default configuration of this breaker.
    #[must_use]
    pub fn config(&self) -> &CircuitBreakerConfig {
        &self.config
    }

    /// Computes the circuit identifier for a request according to [`CircuitScope`].
    #[must_use]
    pub fn circuit_id(&self, method: &str, path: &str, route_name: Option<&str>) -> String {
        Self::circuit_id_for_scope(self.config.scope, method, path, route_name)
    }

    /// Computes the circuit identifier using an explicit [`CircuitScope`].
    #[must_use]
    pub fn circuit_id_for_scope(
        scope: CircuitScope,
        method: &str,
        path: &str,
        route_name: Option<&str>,
    ) -> String {
        let trimmed = path.trim_matches('/');
        match scope {
            CircuitScope::Route => route_name.unwrap_or(trimmed).to_owned(),
            CircuitScope::Path => trimmed
                .split('/')
                .find(|s| !s.is_empty())
                .unwrap_or("root")
                .to_owned(),
            CircuitScope::Endpoint => format!("{method}:{trimmed}"),
        }
    }

    /// Evaluates `circuit_id` using this breaker's configuration.
    ///
    /// When an `Open` circuit's timeout has elapsed, exactly one caller receives
    /// `CircuitState::HalfOpen` with a new `generation`; concurrent callers continue to receive
    /// `CircuitState::Open` until that probe completes or times out.
    #[must_use]
    pub fn evaluate(&self, circuit_id: &str, now_secs_override: Option<u64>) -> CircuitSnapshot {
        self.evaluate_with_config(circuit_id, &self.config, now_secs_override)
    }

    /// Evaluates `circuit_id` using an explicit [`CircuitBreakerConfig`].
    #[must_use]
    pub fn evaluate_with_config(
        &self,
        circuit_id: &str,
        cfg: &CircuitBreakerConfig,
        now_secs_override: Option<u64>,
    ) -> CircuitSnapshot {
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = guard.get_mut(circuit_id) else {
            // Allocate a fresh closed entry with a globally unique generation so eviction and
            // recreation can never collide with an older admission token.
            let generation = self.alloc_generation();
            Self::evict_if_full(&mut guard, cfg.max_circuits, circuit_id);
            guard.insert(
                circuit_id.to_owned(),
                CircuitEntry {
                    state: CircuitState::Closed,
                    failures: 0,
                    opened_at_secs: None,
                    last_touched_secs: now,
                    generation,
                    probe_in_flight: false,
                    probe_started_at_secs: None,
                },
            );
            return CircuitSnapshot {
                state: CircuitState::Closed,
                failures: 0,
                opened_at_secs: None,
                retry_after_secs: 0,
                generation,
            };
        };

        entry.last_touched_secs = now;

        match entry.state {
            CircuitState::Closed => CircuitSnapshot {
                state: CircuitState::Closed,
                failures: entry.failures,
                opened_at_secs: None,
                retry_after_secs: 0,
                generation: entry.generation,
            },
            CircuitState::Open => {
                let opened_at = entry.opened_at_secs.unwrap_or(now);
                let elapsed = now.saturating_sub(opened_at);
                if elapsed >= cfg.timeout_seconds {
                    entry.state = CircuitState::HalfOpen;
                    entry.probe_in_flight = true;
                    entry.probe_started_at_secs = Some(now);
                    entry.generation = self.alloc_generation();
                    CircuitSnapshot {
                        state: CircuitState::HalfOpen,
                        failures: entry.failures,
                        opened_at_secs: entry.opened_at_secs,
                        retry_after_secs: 0,
                        generation: entry.generation,
                    }
                } else {
                    CircuitSnapshot {
                        state: CircuitState::Open,
                        failures: entry.failures,
                        opened_at_secs: Some(opened_at),
                        retry_after_secs: cfg.timeout_seconds.saturating_sub(elapsed),
                        generation: entry.generation,
                    }
                }
            }
            CircuitState::HalfOpen => {
                // Enforce exclusive single-probe admission for every timeout (including 0):
                // while `probe_in_flight` is true, concurrent callers fail fast unless a positive
                // `timeout_seconds` has elapsed since the probe began.
                let probe_started = entry.probe_started_at_secs.unwrap_or(now);
                let probe_elapsed = now.saturating_sub(probe_started);
                let probe_timed_out = cfg.timeout_seconds > 0 && probe_elapsed >= cfg.timeout_seconds;
                if !entry.probe_in_flight || probe_timed_out {
                    entry.probe_in_flight = true;
                    entry.probe_started_at_secs = Some(now);
                    entry.generation = self.alloc_generation();
                    CircuitSnapshot {
                        state: CircuitState::HalfOpen,
                        failures: entry.failures,
                        opened_at_secs: entry.opened_at_secs,
                        retry_after_secs: 0,
                        generation: entry.generation,
                    }
                } else {
                    CircuitSnapshot {
                        state: CircuitState::Open,
                        failures: entry.failures,
                        opened_at_secs: entry.opened_at_secs,
                        retry_after_secs: cfg.timeout_seconds.saturating_sub(probe_elapsed).max(1),
                        generation: entry.generation,
                    }
                }
            }
        }
    }

    /// Returns `true` if `status` or `elapsed_ms` counts as a failure under this configuration.
    #[must_use]
    pub fn is_failure(&self, status: u16, elapsed_ms: u64) -> bool {
        Self::is_failure_for_config(&self.config, status, elapsed_ms)
    }

    /// Returns `true` if `status` or `elapsed_ms` counts as a failure under `cfg`.
    #[must_use]
    pub fn is_failure_for_config(cfg: &CircuitBreakerConfig, status: u16, elapsed_ms: u64) -> bool {
        cfg.error_codes.contains(&status) || elapsed_ms > cfg.slow_threshold_ms
    }

    /// Records a failure for `circuit_id` scoped to the admission `snapshot`.
    pub fn record_failure(
        &self,
        circuit_id: &str,
        snapshot: &CircuitSnapshot,
        now_secs_override: Option<u64>,
    ) {
        self.record_failure_with_config(circuit_id, snapshot, &self.config, now_secs_override);
    }

    /// Records a failure for `circuit_id` scoped to `snapshot` and `cfg`.
    pub fn record_failure_with_config(
        &self,
        circuit_id: &str,
        snapshot: &CircuitSnapshot,
        cfg: &CircuitBreakerConfig,
        now_secs_override: Option<u64>,
    ) {
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);

        let Some(entry) = guard.get_mut(circuit_id) else {
            // Entry was evicted since admission; ignore stale completion.
            return;
        };

        // Ignore completions from superseded or recreated generations.
        if entry.generation != snapshot.generation {
            return;
        }

        entry.last_touched_secs = now;
        match snapshot.state {
            CircuitState::HalfOpen => {
                if entry.state == CircuitState::HalfOpen {
                    entry.failures = entry.failures.saturating_add(1);
                    entry.state = CircuitState::Open;
                    entry.opened_at_secs = Some(now);
                    entry.probe_in_flight = false;
                    entry.probe_started_at_secs = None;
                    entry.generation = self.alloc_generation();
                }
            }
            CircuitState::Closed => {
                if entry.state == CircuitState::Closed {
                    entry.failures = entry.failures.saturating_add(1);
                    if entry.failures >= cfg.failure_threshold.max(1) {
                        entry.state = CircuitState::Open;
                        entry.opened_at_secs = Some(now);
                        entry.probe_in_flight = false;
                        entry.probe_started_at_secs = None;
                        entry.generation = self.alloc_generation();
                    }
                }
            }
            CircuitState::Open => {}
        }
    }

    /// Records a successful response for `circuit_id` scoped to the admission `snapshot`.
    ///
    /// Late successes from older generations are ignored and cannot close a reopened circuit.
    pub fn record_success(
        &self,
        circuit_id: &str,
        snapshot: &CircuitSnapshot,
        now_secs_override: Option<u64>,
    ) {
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(entry) = guard.get_mut(circuit_id) else {
            return;
        };

        if entry.generation != snapshot.generation {
            return;
        }

        entry.last_touched_secs = now;
        match snapshot.state {
            CircuitState::HalfOpen => {
                if entry.state == CircuitState::HalfOpen {
                    entry.state = CircuitState::Closed;
                    entry.failures = 0;
                    entry.opened_at_secs = None;
                    entry.probe_in_flight = false;
                    entry.probe_started_at_secs = None;
                    entry.generation = self.alloc_generation();
                }
            }
            CircuitState::Closed => {
                if entry.state == CircuitState::Closed {
                    entry.failures = entry.failures.saturating_sub(1);
                }
            }
            CircuitState::Open => {}
        }
    }

    /// Releases an in-flight half-open probe if the downstream handler was cancelled or panicked
    /// before recording a result, reopening the circuit so probes cannot leak or hang.
    pub fn release_abandoned_probe(
        &self,
        circuit_id: &str,
        snapshot: &CircuitSnapshot,
        now_secs_override: Option<u64>,
    ) {
        if snapshot.state != CircuitState::HalfOpen {
            return;
        }
        let now = now_secs_override.unwrap_or_else(now_secs);
        let mut guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = guard.get_mut(circuit_id)
            && entry.state == CircuitState::HalfOpen
            && entry.generation == snapshot.generation
        {
            entry.state = CircuitState::Open;
            entry.opened_at_secs = Some(now);
            entry.probe_in_flight = false;
            entry.probe_started_at_secs = None;
            entry.generation = self.alloc_generation();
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

    fn evict_if_full(map: &mut HashMap<String, CircuitEntry>, max_circuits: usize, incoming: &str) {
        let cap = max_circuits.max(1);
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
