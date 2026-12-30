//! Parts that rules of `eslint-plugin-import` and `eslint-plugin-import-x` share.

use super::super::source_code::is_whitespace;

/// Which original a shared rule follows.
///
/// `eslint-plugin-import-x` is a fork of `eslint-plugin-import`. Most rules have one body in
/// `rules/import/`, and `rules/import_x/` calls it with `ImportX`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Original {
    Import,
    ImportX,
}

/// `String.prototype.trim`, which also removes a byte order mark.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_whitespace)
}
