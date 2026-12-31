use lazy_regex::Lazy;
use rustc_hash::FxHashSet;

use oxc_ast::Comment;

use super::{ecma_regex::EcmaRegex, js_text::js_trim};
use crate::{
    context::LintContext,
    eslint_parity::source_code::{is_line_break, is_whitespace},
};

/// ESLint's `COMMENTS_IGNORE_PATTERN`.
static IGNORE_PATTERN: Lazy<EcmaRegex> = Lazy::new(|| {
    let pattern = r"^\s*(?:eslint|jshint\s+|jslint\s+|istanbul\s+|globals?\s+|exported\s+|jscs)";
    EcmaRegex::new(pattern, "u").unwrap()
});

/// Start of the text that explains a comment for ESLint, as in `/* exported a -- used in b.js */`.
static JUSTIFICATION: Lazy<EcmaRegex> = Lazy::new(|| EcmaRegex::new(r"\s-{2,}\s", "u").unwrap());

/// Whether a comment holds instructions for a tool, such as `eslint-disable`.
///
/// Rules about the layout of comments leave these alone.
///
/// @param `value` - Text of the comment without `//` or `/*`.
pub fn is_tool_comment(value: &str) -> bool {
    // Few comments start with one of these letters, and the pattern takes longer
    let first = value.trim_start_matches(is_whitespace).bytes().next();
    matches!(first, Some(b'e' | b'g' | b'i' | b'j')) && IGNORE_PATTERN.is_match(value)
}

/// Text behind the spaces and comments at its start.
pub fn skip_trivia(text: &str) -> &str {
    let mut text = text.trim_start_matches(is_whitespace);
    loop {
        let rest = if let Some(comment) = text.strip_prefix("/*") {
            comment.split_once("*/").map_or("", |(_, rest)| rest)
        } else if let Some(comment) = text.strip_prefix("//") {
            comment.find(is_line_break).map_or("", |end| &comment[end..])
        } else {
            return text;
        };
        text = rest.trim_start_matches(is_whitespace);
    }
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

/// Label and value of a comment that sets up ESLint, `ConfigCommentParser.parseDirective`.
///
/// `None` if the comment has another label. ESLint reads most labels only from block comments, which
/// callers check.
///
/// @param `text` - The comment without `/*` and `*/`.
/// @param `is_label` - Whether the caller reads comments with this first word.
///
/// @example
/// ```ignore
/// directive(" exported a, b -- used in c.js ", |label| label == "exported"); // Some(("exported", "a, b"))
/// ```
pub fn directive(text: &str, is_label: impl Fn(&str) -> bool) -> Option<(&str, &str)> {
    let text = text.trim_start_matches(is_whitespace);
    let (label, value) = text.split_at(text.find(is_whitespace).unwrap_or(text.len()));
    if !is_label(label) {
        return None;
    }
    // Text after ` -- ` explains the comment
    let end = JUSTIFICATION.find(value).map_or(value.len(), |found| found.start);
    Some((label, js_trim(&value[..end])))
}

/// Names in the value of a comment, `ConfigCommentParser.parseListConfig`.
///
/// Only commas separate them, so `a b` is one name.
pub fn listed_names(value: &str) -> impl Iterator<Item = &str> {
    let names = value.split(',').map(|name| {
        let name = js_trim(name);
        let unquoted =
            ['\'', '"'].iter().find_map(|quote| name.strip_prefix(*quote)?.strip_suffix(*quote));
        unquoted.unwrap_or(name)
    });
    names.filter(|name| !name.is_empty())
}

/// Names in the `/* exported a, b */` comments of a file.
///
/// Rules about unused things and about globals call it. ESLint counts a global with such a name as
/// used.
pub fn exported_names<'a>(ctx: &LintContext<'a>) -> impl Iterator<Item = &'a str> {
    let source = ctx.source_text();
    ctx.comments().iter().filter(|comment| comment.is_block()).flat_map(move |comment| {
        let text = comment.content_span().source_text(source);
        let list = directive(text, |label| label == "exported").map(|(_, list)| list);
        listed_names(list.unwrap_or_default())
    })
}
