//! Individual HTML optimization transforms and composable [`Pipeline`].

pub mod collapse_whitespace;
pub mod defer_javascript;
pub mod elide_attributes;
pub mod inline_css;
pub mod insert_dns_prefetch;
pub mod remove_comments;
pub mod remove_quotes;
pub mod trim_urls;

use crate::{Limits, PageSpeedError};

pub use collapse_whitespace::{collapse_whitespace, collapse_whitespace_with_limits};
pub use defer_javascript::{defer_javascript, defer_javascript_with_limits};
pub use elide_attributes::{elide_attributes, elide_attributes_with_limits};
pub use inline_css::{inline_css, inline_css_with_limits};
pub use insert_dns_prefetch::{insert_dns_prefetch, insert_dns_prefetch_with_limits};
pub use remove_comments::{remove_comments, remove_comments_with_limits};
pub use remove_quotes::{remove_quotes, remove_quotes_with_limits};
pub use trim_urls::{trim_urls, trim_urls_with_limits};

/// An individual HTML optimization stage matching one PHP middleware.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Transform {
    /// Extracts inline `style="..."` attributes into a `<style>` block (`InlineCss`).
    InlineCss,
    /// Removes redundant attributes and simplifies boolean attributes (`ElideAttributes`).
    ElideAttributes,
    /// Injects `<link rel="dns-prefetch">` tags into `<head>` (`InsertDNSPrefetch`).
    InsertDnsPrefetch,
    /// Removes HTML, CSS, and JavaScript comments (`RemoveComments`).
    RemoveComments,
    /// Converts `http://` and `https://` URLs in `src`/`href`/`action` to `//` (`TrimUrls`).
    TrimUrls,
    /// Strips void self-closing slashes and safe optional quotes (`RemoveQuotes`).
    RemoveQuotes,
    /// Removes comments and collapses redundant HTML whitespace (`CollapseWhitespace`).
    CollapseWhitespace,
    /// Adds `defer` to external `<script src="...">` tags (`DeferJavascript`).
    DeferJavascript,
}

impl Transform {
    /// Applies this single transform to `html` using `limits`.
    pub fn apply(self, html: &str, limits: &Limits) -> Result<String, PageSpeedError> {
        match self {
            Self::InlineCss => inline_css_with_limits(html, limits),
            Self::ElideAttributes => elide_attributes_with_limits(html, limits),
            Self::InsertDnsPrefetch => insert_dns_prefetch_with_limits(html, limits),
            Self::RemoveComments => remove_comments_with_limits(html, limits),
            Self::TrimUrls => trim_urls_with_limits(html, limits),
            Self::RemoveQuotes => remove_quotes_with_limits(html, limits),
            Self::CollapseWhitespace => collapse_whitespace_with_limits(html, limits),
            Self::DeferJavascript => defer_javascript_with_limits(html, limits),
        }
    }
}

/// A composable sequence of HTML [`Transform`]s with shared [`Limits`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pipeline {
    transforms: Vec<Transform>,
    limits: Limits,
}

impl Default for Pipeline {
    /// Creates a pipeline containing the recommended PHP middleware order:
    /// `InlineCss`, `ElideAttributes`, `InsertDnsPrefetch`, `RemoveComments`, `TrimUrls`,
    /// `RemoveQuotes`, `CollapseWhitespace`, `DeferJavascript`.
    fn default() -> Self {
        Self {
            transforms: vec![
                Transform::InlineCss,
                Transform::ElideAttributes,
                Transform::InsertDnsPrefetch,
                Transform::RemoveComments,
                Transform::TrimUrls,
                Transform::RemoveQuotes,
                Transform::CollapseWhitespace,
                Transform::DeferJavascript,
            ],
            limits: Limits::default(),
        }
    }
}

impl Pipeline {
    /// Creates an empty pipeline with default [`Limits`].
    #[must_use]
    pub fn empty() -> Self {
        Self {
            transforms: Vec::new(),
            limits: Limits::default(),
        }
    }

    /// Creates a pipeline from an explicit list of transforms.
    #[must_use]
    pub fn new(transforms: Vec<Transform>) -> Self {
        Self {
            transforms,
            limits: Limits::default(),
        }
    }

    /// Appends a transform to the pipeline.
    #[must_use]
    pub fn push(mut self, transform: Transform) -> Self {
        self.transforms.push(transform);
        self
    }

    /// Sets the [`Limits`] enforced before each stage.
    #[must_use]
    pub const fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// Returns the configured transforms in execution order.
    #[must_use]
    pub fn transforms(&self) -> &[Transform] {
        &self.transforms
    }

    /// Returns the configured [`Limits`].
    #[must_use]
    pub const fn limits(&self) -> Limits {
        self.limits
    }

    /// Runs every configured transform in order over `html`.
    pub fn run(&self, html: &str) -> Result<String, PageSpeedError> {
        self.limits.check_len(html.len())?;
        let mut current = html.to_owned();
        for &transform in &self.transforms {
            current = transform.apply(&current, &self.limits)?;
        }
        Ok(current)
    }
}
