//! The order, the fix and the `ignore` option that the `sort-keys-custom-order` rules share.

use std::cmp::Ordering;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::ast::{Expression, PropertyKey};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Kind;
use oxc_span::Span;
use oxc_syntax::number::ToJsString;

use crate::{context::LintContext, eslint_parity::utils::ecma_regex::EcmaRegex};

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

/// The name of a property or type member, the way the original reads its key. `object-keys` and
/// `type-keys` call it for every member.
pub fn key_name(key: &PropertyKey<'_>) -> Option<String> {
    let Some(expression) = key.as_expression() else {
        return match key {
            PropertyKey::StaticIdentifier(identifier) => Some(identifier.name.to_string()),
            PropertyKey::StaticStringLiteral(literal) => Some(literal.value.display().to_string()),
            PropertyKey::StaticNumericLiteral(literal) => Some(literal.value.to_js_string()),
            PropertyKey::StaticBigIntLiteral(literal) => Some(literal.value.to_string()),
            _ => None,
        };
    };
    // A computed `[a]` has no name, a computed literal has one
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(literal.value.display().to_string()),
        Expression::NumericLiteral(literal) => Some(literal.value.to_js_string()),
        Expression::BigIntLiteral(literal) => Some(literal.value.to_string()),
        Expression::BooleanLiteral(literal) => Some(literal.value.to_string()),
        Expression::NullLiteral(_) => Some("null".to_string()),
        Expression::RegExpLiteral(literal) => Some(literal.regex.to_string()),
        Expression::TemplateLiteral(template) => {
            template.single_quasi().map(|quasi| quasi.display().to_string())
        }
        _ => None,
    }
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
            let ordering =
                || a.cow_to_lowercase().encode_utf16().cmp(b.cow_to_lowercase().encode_utf16());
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
pub fn check_order<'a>(
    members: impl IntoIterator<Item = Member>,
    kind: &str,
    ordered_keys: &[String],
    sorting: Sorting,
    fixable: bool,
    ctx: &LintContext<'a>,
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
        match member.name.filter(|name| !name.is_empty()) {
            Some(name) => part.push((name, member.span)),
            None => {
                check(&part);
                part.clear();
            }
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
        .map(oxc_parser::Token::span);

    // A comment on the line of the separator before belongs to the member before
    let start = source_code
        .comments_in(Span::new(before.map_or(0, |token| token.end()), span.start))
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
        .map_or_else(|| u32::try_from(ctx.source_text().len()).unwrap_or(u32::MAX), |t| t.start());
    let last_line = source_code.line_of(last.map_or(span.end, oxc_parser::Token::end));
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
    let cwd = std::env::current_dir().unwrap_or_default();
    let (cwd, file): (Vec<_>, Vec<_>) =
        (cwd.components().collect(), ctx.file_path().components().collect());
    let shared = cwd.iter().zip(&file).take_while(|(a, b)| a == b).count();
    let relative: Vec<String> = std::iter::repeat_n("..".to_string(), cwd.len() - shared)
        .chain(file[shared..].iter().map(|c| c.as_os_str().to_string_lossy().into_owned()))
        .collect();
    let relative = relative.join("/");
    ignore.iter().any(|pattern| matches_glob(&relative, pattern))
}

/// `path.matchesGlob` of Node.js, which runs `minimatch`.
fn matches_glob(path: &str, pattern: &str) -> bool {
    // Node.js reads `\` as a separator, not as an escape
    let pattern = pattern.cow_replace('\\', "/");
    let segments = |text: &str| -> Vec<String> {
        text.split('/').filter(|part| !part.is_empty()).map(str::to_string).collect()
    };
    let path = segments(path);
    expand_braces(&pattern)
        .iter()
        // A trailing `/` asks for one in the path, and a relative path of a file has none
        .any(|pattern| !pattern.ends_with('/') && matches_segments(&segments(pattern), &path))
}

/// `{a,b}` and `{1..3}` into one pattern each. Other braces stay as they are.
fn expand_braces(pattern: &str) -> Vec<String> {
    for (open, _) in pattern.match_indices('{') {
        let mut depth = 0;
        let mut commas = Vec::new();
        for (at, char) in pattern[open..].char_indices() {
            let at = open + at;
            match char {
                '{' => depth += 1,
                ',' if depth == 1 => commas.push(at),
                '}' => depth -= 1,
                _ => {}
            }
            if depth > 0 {
                continue;
            }
            let inner = &pattern[open + 1..at];
            let choices: Vec<String> = if commas.is_empty() {
                let Some((Ok(from), Ok(to))) =
                    inner.split_once("..").map(|(a, b)| (a.parse::<i32>(), b.parse::<i32>()))
                else {
                    break;
                };
                (from.min(to)..=from.max(to)).map(|number| number.to_string()).collect()
            } else {
                let ends = commas.iter().copied().chain([at]);
                std::iter::once(open)
                    .chain(commas.iter().copied())
                    .zip(ends)
                    .map(|(start, end)| pattern[start + 1..end].to_string())
                    .collect()
            };
            return choices
                .iter()
                .flat_map(|choice| {
                    expand_braces(&format!("{}{choice}{}", &pattern[..open], &pattern[at + 1..]))
                })
                .collect();
        }
    }
    vec![pattern.to_string()]
}

fn matches_segments(pattern: &[String], path: &[String]) -> bool {
    let Some((first, rest)) = pattern.split_first() else { return path.is_empty() };
    if first != "**" {
        return path.split_first().is_some_and(|(name, path)| {
            matches_segment(first, name) && matches_segments(rest, path)
        });
    }
    // At the end, `**` needs a name. Elsewhere it may stand for nothing. It skips no dot folder.
    for skipped in 0..=path.len() {
        let done = if rest.is_empty() {
            skipped == path.len() && skipped > 0
        } else {
            matches_segments(rest, &path[skipped..])
        };
        if done {
            return true;
        }
        if path.get(skipped).is_some_and(|name| name.starts_with('.')) {
            break;
        }
    }
    false
}

fn matches_segment(pattern: &str, name: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let (regex, is_pattern) = glob_to_regex(&chars);
    // A wildcard does not stand for the dot of a hidden file
    if is_pattern {
        let dot_written = pattern.starts_with('.') || pattern.starts_with("[.]");
        if name == "." || name == ".." || (name.starts_with('.') && !dot_written) {
            return false;
        }
    }
    // Only a segment with a wildcard ignores case, on the systems whose file names do
    let ignore_case = is_pattern && cfg!(any(target_os = "macos", target_os = "windows"));
    EcmaRegex::new(&format!("^(?:{regex})$"), if ignore_case { "i" } else { "" })
        .is_ok_and(|regex| regex.is_match(name))
}

/// The regular expression of one path segment, and whether it has any wildcard.
fn glob_to_regex(glob: &[char]) -> (String, bool) {
    let mut regex = String::new();
    let mut is_pattern = false;
    let mut at = 0;
    while at < glob.len() {
        let char = glob[at];
        // `?(…)`, `*(…)`, `+(…)`, `@(…)` and `!(…)`
        if "?*+@!".contains(char)
            && glob.get(at + 1) == Some(&'(')
            && let Some((choices, after)) = group(glob, at + 1)
        {
            let choices = choices.join("|");
            is_pattern = true;
            if char == '!' {
                let (rest, _) = glob_to_regex(&glob[after..]);
                regex.push_str(&format!("(?!(?:{choices}){rest}$)[^/]*?{rest}"));
                break;
            }
            let repeat = if char == '@' { String::new() } else { char.to_string() };
            regex.push_str(&format!("(?:{choices}){repeat}"));
            at = after;
            continue;
        }
        match char {
            '*' => {
                regex.push_str("[^/]*?");
                is_pattern = true;
            }
            '?' => {
                regex.push_str("[^/]");
                is_pattern = true;
            }
            '[' => {
                if let Some((class, after)) = class(glob, at) {
                    is_pattern |= class.len() > 2;
                    regex.push_str(&class);
                    at = after;
                    continue;
                }
                regex.push_str("\\[");
            }
            char => push_literal(&mut regex, char),
        }
        at += 1;
    }
    (regex, is_pattern)
}

fn push_literal(regex: &mut String, char: char) {
    if "^$\\.*+?()[]{}|/".contains(char) {
        regex.push('\\');
    }
    regex.push(char);
}

/// The alternatives of the group whose `(` is at `open`, and the index behind its `)`.
fn group(glob: &[char], open: usize) -> Option<(Vec<String>, usize)> {
    let mut depth = 0;
    let mut start = open + 1;
    let mut choices = Vec::new();
    for (at, char) in glob.iter().enumerate().skip(open) {
        match char {
            '(' => depth += 1,
            '|' if depth == 1 => {
                choices.push(glob_to_regex(&glob[start..at]).0);
                start = at + 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    choices.push(glob_to_regex(&glob[start..at]).0);
                    return Some((choices, at + 1));
                }
            }
            _ => {}
        }
    }
    None
}

/// The character class that starts at `open`, and the index behind it. A class of one character
/// is that character, so that `is_pattern` stays false for it.
fn class(glob: &[char], open: usize) -> Option<(String, usize)> {
    let mut at = open + 1;
    let negated = matches!(glob.get(at), Some('!' | '^'));
    if negated {
        at += 1;
    }
    let mut members = String::new();
    let start = at;
    while at < glob.len() && (glob[at] != ']' || at == start) {
        // `[[:alpha:]]` and its like
        if glob[at] == '['
            && glob.get(at + 1) == Some(&':')
            && let Some(length) = glob[at + 2..].windows(2).position(|pair| pair == [':', ']'])
        {
            let name: String = glob[at + 2..at + 2 + length].iter().collect();
            members.push_str(match name.as_str() {
                "alpha" => "a-zA-Z",
                "digit" => "0-9",
                "alnum" => "a-zA-Z0-9",
                "lower" => "a-z",
                "upper" => "A-Z",
                "space" => "\\s",
                "word" => "a-zA-Z0-9_",
                _ => return None,
            });
            at += length + 4;
            continue;
        }
        if "\\[]^".contains(glob[at]) {
            members.push('\\');
        }
        members.push(glob[at]);
        at += 1;
    }
    if at >= glob.len() || members.is_empty() {
        return None;
    }
    if !negated && at == start + 1 {
        let mut literal = String::new();
        push_literal(&mut literal, glob[start]);
        return Some((literal, at + 1));
    }
    Some((format!("[{}{members}]", if negated { "^" } else { "" }), at + 1))
}
