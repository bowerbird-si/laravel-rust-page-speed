//! Service provider for `laravel-rust-page-speed`.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\ServiceProvider`.

use laravel::config::{Config, Env};
use laravel::foundation::ServiceProvider;

/// Registers the [`PageSpeedConfig`](crate::PageSpeedConfig) configuration section.
///
/// Add this provider to your Laravel for Rust application:
///
/// ```no_run
/// use laravel::foundation::Application;
/// use laravel_rust_page_speed::PageSpeedServiceProvider;
///
/// let _app = Application::configure()
///     .with_providers(|providers| {
///         providers.add(PageSpeedServiceProvider::new());
///     })
///     .create();
/// ```
///
/// Middleware are registered explicitly on routes or middleware groups, matching PHP's setup.
#[derive(Clone, Copy, Debug, Default)]
pub struct PageSpeedServiceProvider;

impl PageSpeedServiceProvider {
    /// Creates a new [`PageSpeedServiceProvider`].
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ServiceProvider for PageSpeedServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }
}
