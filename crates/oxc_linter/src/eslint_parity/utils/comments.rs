use lazy_regex::Lazy;

use oxc_ast::Comment;

use super::{ecma_regex::EcmaRegex, js_text::js_trim};
use crate::{context::LintContext, eslint_parity::source_code::is_whitespace};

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

/// Whether a comment sets up ESLint, `astUtils.isDirectiveComment`.
///
/// Rules about the words of a comment leave these alone.
///
/// @param `value` - Text of the comment without `//` or `/*`.
pub fn is_directive_comment(comment: &Comment, value: &str) -> bool {
    let value = js_trim(value);
    if comment.is_line() {
        return value.starts_with("eslint-");
    }
    ["eslint-", "eslint ", "global ", "globals ", "exported "]
        .iter()
        .any(|start| value.starts_with(start))
}

/// Names in the `/* exported a, b */` comments of a file.
///
/// Rules about unused things call it. ESLint counts a global with such a name as used.
pub fn exported_names<'a>(ctx: &LintContext<'a>) -> impl Iterator<Item = &'a str> {
    let source = ctx.source_text();
    ctx.comments().iter().filter(|comment| comment.is_block()).flat_map(move |comment| {
        let text = comment.content_span().source_text(source).trim_start_matches(is_whitespace);
        let list = text
            .strip_prefix("exported")
            .filter(|list| list.starts_with(is_whitespace))
            // Text after ` -- ` explains the comment
            .map_or("", |list| list.split_once(" --").map_or(list, |(list, _)| list));
        list.split(|char: char| is_whitespace(char) || char == ',')
            .map(|name| name.split_once(':').map_or(name, |(name, _)| name))
            .filter(|name| !name.is_empty())
    })
}
