use lazy_regex::{Lazy, Regex};

use super::js_regex::js_regex;

/// ESLint's `COMMENTS_IGNORE_PATTERN`.
static IGNORE_PATTERN: Lazy<Regex> = Lazy::new(|| {
    js_regex(r"^\s*(?:eslint|jshint\s+|jslint\s+|istanbul\s+|globals?\s+|exported\s+|jscs)")
        .unwrap()
});

/// Whether a comment holds instructions for a tool, such as `eslint-disable`.
///
/// Rules about the layout of comments leave these alone.
///
/// @param `value` - Text of the comment without `//` or `/*`.
pub fn is_tool_comment(value: &str) -> bool {
    IGNORE_PATTERN.is_match(value)
}
