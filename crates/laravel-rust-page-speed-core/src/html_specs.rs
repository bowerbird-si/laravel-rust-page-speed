//! HTML5 element specifications.
//!
//! Port of `VinkiusLabs\LaravelPageSpeed\Entities\HtmlSpecs`.

/// All 14 HTML5 void elements (self-closing elements that cannot have content).
///
/// Matches `HtmlSpecs::voidElements()` in PHP.
pub const VOID_ELEMENTS: &[&str] = &[
    "area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track",
    "wbr",
];

/// Returns the list of HTML5 void element tag names in lowercase.
///
/// Equivalent to `HtmlSpecs::voidElements()` in PHP.
#[must_use]
pub const fn void_elements() -> &'static [&'static str] {
    VOID_ELEMENTS
}

/// Returns `true` if `tag_name` is an HTML5 void element (ASCII case-insensitive).
#[must_use]
pub fn is_void_element(tag_name: &str) -> bool {
    VOID_ELEMENTS
        .iter()
        .any(|void| void.eq_ignore_ascii_case(tag_name))
}
