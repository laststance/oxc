//! The order, the fix and the `ignore` option that the `sort-keys-custom-order` rules share.

use std::{cmp::Ordering, path::Path};

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{js_text::compare_text, minimatch::Minimatch, node_path},
};

/// Order of the keys that `orderedKeys` does not list.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Sorting {
    /// Alphabetical, ignoring case.
    #[default]
    Asc,
    /// Reverse alphabetical, ignoring case.
    Desc,
    /// Any order.
    None,
}

/// Options of the rules that only sort.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SortOptions {
    /// Keys that come first, in this order.
    pub ordered_keys: Vec<String>,
    /// Order of the other keys.
    pub sorting: Sorting,
    /// Globs for files to skip, from the folder that the linter runs in.
    pub ignore: Vec<String>,
}

/// One entry of a list to sort.
pub struct Member {
    /// `None` or an empty name splits the list, and each part is sorted alone.
    pub name: Option<String>,
    pub span: Span,
}

/// Listed keys first in the listed order, then the others by `sorting`.
fn compare(a: &str, b: &str, ordered_keys: &[String], sorting: Sorting) -> Ordering {
    let rank = |name: &str| ordered_keys.iter().position(|key| key == name);
    match (rank(a), rank(b)) {
        (Some(a), Some(b)) => a.cmp(&b),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => {
            // JavaScript compares strings by UTF-16 code units
            let ordering = || {
                // ASCII needs no copy, and its UTF-16 order is its byte order
                if a.is_ascii() && b.is_ascii() {
                    return a
                        .bytes()
                        .map(|byte| byte.to_ascii_lowercase())
                        .cmp(b.bytes().map(|byte| byte.to_ascii_lowercase()));
                }
                compare_text(&a.cow_to_lowercase(), &b.cow_to_lowercase())
            };
            match sorting {
                Sorting::Asc => ordering(),
                Sorting::Desc => ordering().reverse(),
                Sorting::None => Ordering::Equal,
            }
        }
    }
}

/// Reports every member that stands after one it should precede. The first report of a part
/// carries the fix that sorts the whole part. Declare `tokens` on a rule that calls it.
///
/// @param kind - What the message calls the members, such as `object` or `type`.
/// @param fixable - Whether this list may be rewritten.
pub fn check_order(
    members: impl IntoIterator<Item = Member>,
    kind: &str,
    ordered_keys: &[String],
    sorting: Sorting,
    fixable: bool,
    ctx: &LintContext<'_>,
) {
    let check = |part: &[(String, Span)]| {
        let order = |a: &str, b: &str| compare(a, b, ordered_keys, sorting);
        let mut misplaced = (1..part.len())
            .filter(|&index| order(&part[index - 1].0, &part[index].0) == Ordering::Greater)
            .peekable();
        let Some(&first) = misplaced.peek() else { return };
        for index in misplaced {
            let (name, span) = &part[index];
            let diagnostic = OxcDiagnostic::warn(format!(
                "Expected {kind} keys to be in correct order. '{name}' should be before '{}'.",
                part[index - 1].0
            ))
            .with_label(*span);
            if fixable && index == first {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    let mut sorted: Vec<usize> = (0..part.len()).collect();
                    sorted.sort_by(|&a, &b| order(&part[a].0, &part[b].0));
                    let spans: Vec<Span> = part.iter().map(|(_, span)| *span).collect();
                    let (range, text) = sorted_text(&spans, &sorted, ctx);
                    fixer.replace(range, text).with_message("Sort the keys")
                });
            } else {
                ctx.diagnostic(diagnostic);
            }
        }
    };
    let mut part: Vec<(String, Span)> = Vec::new();
    for member in members {
        if let Some(name) = member.name.filter(|name| !name.is_empty()) {
            part.push((name, member.span));
        } else {
            check(&part);
            part.clear();
        }
    }
    check(&part);
}

/// A member with the comments and the separator around it, as offsets into the source.
struct Piece {
    /// Where its leading comments start.
    start: u32,
    /// Where its separator starts.
    body_end: u32,
    /// The `,` or `;` behind it, empty if there is none.
    separator: Span,
    /// Where its trailing comment ends.
    end: u32,
}

fn piece(span: Span, ctx: &LintContext<'_>) -> Piece {
    let source_code = ctx.source_code();
    let is_separator = |kind: Kind| matches!(kind, Kind::Comma | Kind::Semicolon);
    let before = source_code.token_before(span.start);
    let last = source_code.last_token(span);
    let separator = last
        .filter(|token| is_separator(token.kind()))
        .or_else(|| source_code.token_after(span.end).filter(|token| is_separator(token.kind())))
        .map(Token::span);

    // A comment on the line of the separator before belongs to the member before
    let start = source_code
        .comments_in(Span::new(before.map_or(0, Token::end), span.start))
        .iter()
        .find(|comment| {
            before.is_none_or(|before| {
                before.kind() == Kind::LCurly
                    || source_code.line_of(comment.span.start) > source_code.line_of(before.end())
            })
        })
        .map_or(span.start, |comment| comment.span.start);

    let body_end = separator.map_or(span.end, |separator| separator.start);
    let separator_end = separator.map_or(span.end, |separator| separator.end);
    let next = source_code
        .token_after(separator_end.max(span.end))
        .map_or_else(|| u32::try_from(ctx.source_text().len()).unwrap_or(u32::MAX), Token::start);
    let last_line = source_code.line_of(last.map_or(span.end, Token::end));
    let from = separator.map_or(span.end, |separator| separator.end);
    let end = source_code
        .comments_in(Span::new(from, next.max(from)))
        .iter()
        .rfind(|comment| source_code.line_of(comment.span.start) == last_line)
        .map_or(separator_end, |comment| comment.span.end);
    Piece { start, body_end, separator: separator.unwrap_or_else(|| Span::empty(span.end)), end }
}

/// The members in `sorted` order. Separators and the text between two members stay in place.
fn sorted_text(spans: &[Span], sorted: &[usize], ctx: &LintContext<'_>) -> (Span, String) {
    let source = ctx.source_text();
    // `String.prototype.slice`, which is empty when the end comes before the start
    let slice = |start: u32, end: u32| source.get(start as usize..end as usize).unwrap_or_default();
    let pieces: Vec<Piece> = spans.iter().map(|&span| piece(span, ctx)).collect();
    let mut text = String::new();
    for (place, &from) in sorted.iter().enumerate() {
        let (moved, here) = (&pieces[from], &pieces[place]);
        text.push_str(slice(moved.start, moved.body_end));
        text.push_str(slice(here.separator.start, here.separator.end));
        // What follows the separator of the moved member, such as its comment
        text.push_str(slice(moved.separator.end, moved.end));
        if let Some(next) = pieces.get(place + 1) {
            text.push_str(slice(here.end, next.start));
        }
    }
    let range = Span::new(pieces[0].start, pieces[pieces.len() - 1].end);
    (range, text)
}

/// Whether an `ignore` glob matches the file, relative to the folder that the linter runs in.
/// All four rules call it before they look at the file.
pub fn is_ignored(ignore: &[String], ctx: &LintContext<'_>) -> bool {
    if ignore.is_empty() {
        return false;
    }
    let unix = |path: &Path| path.to_string_lossy().cow_replace('\\', "/").into_owned();
    let relative = node_path::relative(&unix(ctx.cwd()), &unix(ctx.file_path()));
    ignore.iter().any(|pattern| Minimatch::node(pattern).matches(&relative))
}
