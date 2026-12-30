use lazy_regex::Lazy;
use rustc_hash::FxHashSet;

use super::ecma_regex::EcmaRegex;
use crate::context::LintContext;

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

/// Zero-based lines that hold a comment and no code.
pub fn comment_lines(ctx: &LintContext) -> FxHashSet<usize> {
    let source_code = ctx.source_code();
    let mut lines = FxHashSet::default();
    // A `#!` line is a comment too, and the lines of the others are the same
    for comment in source_code.comment_spans() {
        let mut start = source_code.line_of(comment.start);
        let mut end = source_code.line_of(comment.end) + 1;
        // A line that code shares with the comment is not a comment line
        if source_code
            .token_before(comment.start)
            .is_some_and(|token| source_code.is_same_line(token.end(), comment.start))
        {
            start += 1;
        }
        if source_code
            .token_after(comment.end)
            .is_some_and(|token| source_code.is_same_line(comment.end, token.start()))
        {
            end -= 1;
        }
        lines.extend(start..end);
    }
    lines
}
