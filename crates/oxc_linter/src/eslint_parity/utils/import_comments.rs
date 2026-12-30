//! Comments around a statement that move with it when a fix moves the statement.

use std::sync::LazyLock;

use oxc_ast::Comment;
use oxc_span::Span;

use crate::eslint_parity::SourceCode;

use super::ecma_regex::EcmaRegex;

/// Comment that starts at an offset, if the next token or comment there is one.
fn comment_at<'c>(source_code: &SourceCode<'c>, start: u32) -> Option<&'c Comment> {
    let comments = source_code.comments();
    comments.binary_search_by_key(&start, |comment| comment.span.start).ok().map(|at| &comments[at])
}

fn next_comment<'c>(source_code: &SourceCode<'c>, end: u32) -> Option<&'c Comment> {
    comment_at(source_code, source_code.token_or_comment_after(end)?.start)
}

fn previous_comment<'c>(source_code: &SourceCode<'c>, start: u32) -> Option<&'c Comment> {
    comment_at(source_code, source_code.token_or_comment_before(start)?.start)
}

/// Whether a comment is on one line, and that is the last line of the node.
fn is_on_last_line(source_code: &SourceCode, comment: &Comment, node: Span) -> bool {
    let line = source_code.line_of(comment.span.end);
    source_code.line_of(comment.span.start) == line && source_code.line_of(node.end) == line
}

/// End of the last comment that follows a node on its last line, or the end of the node.
pub fn end_with_comments(source_code: &SourceCode, node: Span) -> u32 {
    let mut end = node.end;
    // The originals look at 100 tokens at most
    for _ in 0..100 {
        match next_comment(source_code, end) {
            Some(comment) if is_on_last_line(source_code, comment, node) => end = comment.span.end,
            _ => break,
        }
    }
    end
}

/// The first comment in front of a node on its last line, or the node.
pub fn first_with_comments(source_code: &SourceCode, node: Span) -> Span {
    let mut first = node;
    for _ in 0..100 {
        match previous_comment(source_code, first.start) {
            Some(comment) if is_on_last_line(source_code, comment, node) => first = comment.span,
            _ => break,
        }
    }
    first
}

/// Matches `@ts-check` and `@ts-nocheck`, which count for the whole file at its top.
static TS_CHECK: LazyLock<EcmaRegex> =
    LazyLock::new(|| EcmaRegex::new(r"^[/*\s]*@ts-(?:no)?check([\s:]|$)", "i").unwrap());

static TRIPLE_SLASH: LazyLock<EcmaRegex> = LazyLock::new(|| {
    EcmaRegex::new(r"^\s*\/\s*<(reference|amd-module|amd-dependency)", "").unwrap()
});

/// Matches comments that are about the line below them.
static NEXT_LINE_DIRECTIVE: LazyLock<EcmaRegex> = LazyLock::new(|| {
    EcmaRegex::new(
        r"^[ \t/*]*(?:@ts-(?:expect-error|ignore)(?!\w)|(?:(?:eslint|oxlint)-disable-next-line|biome-ignore|prettier-ignore|type-coverage:ignore-next-line)(?![\w-]))",
        "i",
    )
    .unwrap()
});

/// Comments on the lines right above a node, as `getLeadingComments` of `eslint-plugin-import-x`
/// finds them.
///
/// Comments at the top of the file belong to the file, and not to the node.
pub fn leading_comments<'c>(source_code: &SourceCode<'c>, node: Span) -> Vec<&'c Comment> {
    let mut comments = vec![];
    let mut below = node.start;
    while let Some(comment) = previous_comment(source_code, below) {
        if source_code.line_of(comment.span.end) + 1 != source_code.line_of(below) {
            break;
        }
        let before = source_code.token_or_comment_before(comment.span.start);
        let first_line = source_code.line_of(comment.span.start);
        let value = source_code.text_of(comment.content_span());
        if before.is_some_and(|before| source_code.line_of(before.end) == first_line)
            || TS_CHECK.is_match(value)
            || (comment.is_line() && TRIPLE_SLASH.is_match(value))
        {
            break;
        }
        comments.push(comment);
        below = comment.span.start;
    }
    comments.reverse();
    // A token before them means that they are not at the top
    if comments.first().is_some_and(|first| source_code.token_before(first.span.start).is_none()) {
        let directive = comments.iter().position(|comment| {
            NEXT_LINE_DIRECTIVE.is_match(source_code.text_of(comment.content_span()))
        });
        return directive.map_or_default(|at| comments.split_off(at));
    }
    comments
}

/// Comments that start on the last line of a node, and those that start where one of them ends.
///
/// `getTrailingComments` of `eslint-plugin-import-x`.
pub fn trailing_comments<'c>(source_code: &SourceCode<'c>, node: Span) -> Vec<&'c Comment> {
    let mut comments = vec![];
    let mut end = node.end;
    while let Some(comment) = next_comment(source_code, end) {
        if source_code.line_of(comment.span.start) != source_code.line_of(end) {
            break;
        }
        comments.push(comment);
        end = comment.span.end;
    }
    comments
}

/// End of the line after a node and its comments, with the line break.
pub fn end_of_line_with_comments(source_code: &SourceCode, node: Span) -> u32 {
    let mut end = end_with_comments(source_code, node);
    for byte in &source_code.text().as_bytes()[end as usize..] {
        match byte {
            b'\n' => return end + 1,
            b' ' | b'\t' | b'\r' => end += 1,
            _ => break,
        }
    }
    end
}

/// Start of a node with the comments and the spaces in front of it on the line.
///
/// @param `with_lines_above` - Also take the comments right above, as `eslint-plugin-import-x` does.
pub fn start_of_line_with_comments(
    source_code: &SourceCode,
    node: Span,
    with_lines_above: bool,
) -> u32 {
    let mut first = first_with_comments(source_code, node);
    if with_lines_above && let Some(comment) = leading_comments(source_code, first).first() {
        first = comment.span;
    }
    let text = source_code.text();
    // A byte order mark is not a part of the text for ESLint
    let file_start = if text.starts_with('\u{feff}') { 3 } else { 0 };
    // `eslint-plugin-import` never takes the first character of the file
    let limit = if with_lines_above { file_start } else { file_start + 1 };
    let mut start = first.start;
    while start > limit && matches!(text.as_bytes()[start as usize - 1], b' ' | b'\t') {
        start -= 1;
    }
    start
}
