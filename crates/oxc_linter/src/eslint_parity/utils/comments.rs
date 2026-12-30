use lazy_regex::Lazy;

use super::ecma_regex::EcmaRegex;

/// ESLint's `COMMENTS_IGNORE_PATTERN`.
static IGNORE_PATTERN: Lazy<EcmaRegex> = Lazy::new(|| {
    let pattern = r"^\s*(?:eslint|jshint\s+|jslint\s+|istanbul\s+|globals?\s+|exported\s+|jscs)";
    EcmaRegex::new(pattern, "u").unwrap()
});

/// Whether a comment holds instructions for a tool, such as `eslint-disable`.
///
/// Rules about the layout of comments leave these alone.
///
/// @param `value` - Text of the comment without `//` or `/*`.
pub fn is_tool_comment(value: &str) -> bool {
    IGNORE_PATTERN.is_match(value)
}
