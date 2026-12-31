use std::fmt::Write;

use oxc_allocator::Allocator;
use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_regular_expression::{LiteralParser, Options};
use oxc_span::Span;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::is_global_reference, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoControlRegex;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows control characters, from `\x00` to `\x1F`, in regular expressions.
    ///
    /// ### Why is this bad?
    ///
    /// Control characters are invisible and rare in text, so one is most often a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const pattern = /\x1f/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const pattern = /\x20/;
    /// ```
    NoControlRegex,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow control characters in regular expressions.",
);

/// A control character, and the range of the pattern that writes it.
struct ControlCharacter {
    start: usize,
    end: usize,
    value: u32,
}

/// The control characters that a pattern writes as themselves, `\xHH`, `\uHHHH` or `\u{H}`.
///
/// Gives them in the order in which the original reads them.
fn control_characters(pattern: &str, is_unicode: bool) -> Vec<ControlCharacter> {
    let bytes = pattern.as_bytes();
    let hex = |from: usize, length: usize| -> Option<u32> {
        let digits = pattern.get(from..from + length)?;
        digits.bytes().all(|byte| byte.is_ascii_hexdigit()).then_some(())?;
        u32::from_str_radix(digits, 16).ok()
    };
    let mut found = vec![];
    let mut class_depth = 0u32;
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        let mut push = |end: usize, value: u32| {
            if value <= 0x1f {
                found.push(ControlCharacter { start, end, value });
            }
        };
        match bytes[at] {
            b'\\' => match bytes.get(at + 1) {
                Some(b'x') => {
                    if let Some(value) = hex(at + 2, 2) {
                        push(at + 4, value);
                        at += 4;
                    } else {
                        at += 2;
                    }
                }
                Some(b'u') => {
                    let braced = (is_unicode && bytes.get(at + 2) == Some(&b'{'))
                        .then(|| pattern[at + 3..].find('}'))
                        .flatten();
                    if let Some(length) = braced {
                        let digits = &pattern[at + 3..at + 3 + length];
                        if let Ok(value) = u32::from_str_radix(digits, 16) {
                            push(at + 4 + length, value);
                        }
                        at += 4 + length;
                    } else if let Some(value) = hex(at + 2, 4) {
                        push(at + 6, value);
                        at += 6;
                    } else {
                        at += 2;
                    }
                }
                // Without a letter behind it, `\` stands for itself and `c` comes next
                Some(b'c') => match bytes.get(at + 2) {
                    Some(letter) if letter.is_ascii_alphabetic() => at += 3,
                    Some(b'0'..=b'9' | b'_') if class_depth > 0 && !is_unicode => at += 3,
                    _ => at += 1,
                },
                // Any other escape takes the next character with it
                Some(_) => at += 1 + pattern[at + 1..].chars().next().map_or(1, char::len_utf8),
                None => at += 1,
            },
            byte => {
                // Only the `v` flag nests classes, and nesting only matters for `\c`
                if byte == b'[' {
                    class_depth += 1;
                } else if byte == b']' {
                    class_depth = class_depth.saturating_sub(1);
                }
                if byte < 0x20 {
                    push(at + 1, u32::from(byte));
                }
                at += 1;
            }
        }
    }
    found
}

/// How `regexpp` reads references, which depends on the pass that fails.
#[derive(Clone, Copy)]
enum Reading {
    /// Without `u` it reads the pattern once with `\k` as a plain `k`.
    FirstPass,
    /// The other reading: a named group can come later, so a `\k<name>` is only checked at the end.
    NamedReferences {
        /// With `u` or `v`, a number above this is an error right away.
        groups: Option<usize>,
    },
}

/// The number of capturing groups in a pattern, which `regexpp` counts before it reads it.
fn count_groups(pattern: &str) -> usize {
    let mut count = 0;
    let mut in_class = false;
    let mut chars = pattern.char_indices();
    while let Some((at, char)) = chars.next() {
        match char {
            '\\' => {
                chars.next();
            }
            '[' => in_class = true,
            ']' => in_class = false,
            '(' if !in_class => {
                let rest = &pattern[at + 1..];
                let is_named = rest.starts_with("?<") && !rest[2..].starts_with(['=', '!']);
                count += usize::from(!rest.starts_with('?') || is_named);
            }
            _ => {}
        }
    }
    count
}

/// Rewrites the references of a prefix, so that Oxc judges it as `regexpp` would while reading on.
fn rewrite_references(prefix: &str, reading: Reading) -> String {
    let mut kept = String::with_capacity(prefix.len());
    let mut chars = prefix.chars().peekable();
    let mut in_class = false;
    while let Some(char) = chars.next() {
        if char != '\\' {
            in_class = char == '[' || (in_class && char != ']');
            kept.push(char);
            continue;
        }
        match (reading, chars.next()) {
            (Reading::FirstPass, Some('k')) => kept.push('k'),
            (Reading::NamedReferences { groups: Some(groups) }, Some(digit @ '1'..='9'))
                if !in_class =>
            {
                let mut number = String::from(digit);
                number.extend(std::iter::from_fn(|| chars.next_if(char::is_ascii_digit)));
                if number.parse::<usize>().is_ok_and(|number| number <= groups) {
                    kept.push('.');
                } else {
                    kept.push('\\');
                    kept.push_str(&number);
                }
            }
            (Reading::NamedReferences { .. }, Some('k'))
                if !in_class && chars.peek() == Some(&'<') =>
            {
                // With its `<` in front
                let name: String = std::iter::from_fn(|| chars.next_if(|c| *c != '>')).collect();
                let is_name = name.len() > 1
                    && !name[1..].starts_with(|c: char| c.is_ascii_digit())
                    && name[1..].chars().all(|c| c.is_alphanumeric() || c == '_' || c == '$');
                if is_name && chars.next_if_eq(&'>').is_some() {
                    kept.push('.');
                } else {
                    kept.push_str("\\k");
                    kept.push_str(&name);
                }
            }
            (_, next) => {
                kept.push(char);
                kept.extend(next);
            }
        }
    }
    kept
}

/// The brackets that close what `prefix` leaves open.
fn closers(prefix: &str, is_unicode_sets: bool) -> String {
    let mut open: Vec<char> = vec![];
    let mut chars = prefix.chars().peekable();
    while let Some(char) = chars.next() {
        let in_class = matches!(open.last(), Some(']' | '}'));
        match char {
            '\\' => {
                if chars.next() == Some('q') && is_unicode_sets && chars.next_if_eq(&'{').is_some()
                {
                    open.push('}');
                }
            }
            '[' if !in_class || is_unicode_sets => open.push(']'),
            '(' if !in_class => open.push(')'),
            ']' | ')' | '}' if open.last() == Some(&char) => {
                open.pop();
            }
            _ => {}
        }
    }
    open.into_iter().rev().collect()
}

/// Whether the pattern holds `\A` or `\z`, which Oxc reads with `u` and `regexpp` does not know.
fn has_buffer_boundary(pattern: &str) -> bool {
    let mut chars = pattern.chars();
    std::iter::from_fn(|| chars.find(|char| *char == '\\').and_then(|_| chars.next()))
        .any(|escaped| matches!(escaped, 'A' | 'z'))
}

/// Why `regexpp` cannot read `pattern`, if it cannot. Oxc's parser judges it.
fn syntax_error(pattern: &str, flags: Option<&str>) -> Option<String> {
    if flags.is_some() && has_buffer_boundary(pattern) {
        return Some("Invalid escape".to_string());
    }
    let allocator = Allocator::default();
    LiteralParser::new(&allocator, pattern, flags, Options::default())
        .parse()
        .err()
        .map(|error| error.message.to_string())
}

/// Why Oxc cannot read `prefix`, once its references are rewritten and its brackets are closed.
fn prefix_error(prefix: &str, flags: Option<&str>, reading: Reading) -> Option<String> {
    let prefix = rewrite_references(prefix, reading);
    let closed = format!("{prefix}{}", closers(&prefix, flags == Some("v")));
    syntax_error(&closed, flags)
}

/// Keeps the characters that the original reads before it gives up on a broken pattern.
fn keep_read(found: &mut Vec<ControlCharacter>, pattern: &str, flags: Option<&str>) {
    let reading = match flags {
        Some(_) => Reading::NamedReferences { groups: Some(count_groups(pattern)) },
        // Named groups make `regexpp` read a second time, if the first time works
        None if syntax_error(&rewrite_references(pattern, Reading::FirstPass), flags).is_some() => {
            Reading::FirstPass
        }
        None => Reading::NamedReferences { groups: None },
    };
    found.retain(|found| match prefix_error(&pattern[..found.end], flags, reading) {
        None => true,
        // The original reads both ends of a range before it compares them
        Some(message) => {
            message.contains("range out of order")
                && prefix_error(&pattern[..found.start], flags, reading).is_none()
        }
    });
}

/// Reports the control characters of a pattern.
///
/// @param flags - `u` or `v` if the pattern has that flag.
/// @param is_string - A string can hold a broken pattern, a literal cannot.
fn check(pattern: &str, flags: Option<&str>, is_string: bool, span: Span, ctx: &LintContext) {
    let mut found = control_characters(pattern, flags.is_some());
    if found.is_empty() {
        return;
    }
    // The original keeps what it read before the pattern broke
    if is_string && syntax_error(pattern, flags).is_some() {
        keep_read(&mut found, pattern, flags);
        if found.is_empty() {
            return;
        }
    }
    let mut list = String::new();
    for (index, found) in found.iter().enumerate() {
        let separator = if index == 0 { "" } else { ", " };
        write!(list, "{separator}\\x{:02x}", found.value).unwrap();
    }
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "Unexpected control character(s) in regular expression: {list}."
        ))
        .with_label(span),
    );
}

/// The flag that changes how a pattern is read.
fn unicode_flag(flags: &str) -> Option<&'static str> {
    if flags.contains('u') { Some("u") } else { flags.contains('v').then_some("v") }
}

/// `u` and `v` together break every pattern.
fn has_both_unicode_flags(flags: &str) -> bool {
    flags.contains('u') && flags.contains('v')
}

impl Rule for NoControlRegex {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::RegExpLiteral(literal) => {
                let flags = literal.regex.flags.to_inline_string();
                let pattern = literal.regex.pattern.text.as_str();
                check(pattern, unicode_flag(flags.as_str()), false, literal.span, ctx);
            }
            // A string can only be a pattern as the first argument of `RegExp`
            AstKind::CallExpression(call) => check_call(&call.callee, &call.arguments, ctx),
            AstKind::NewExpression(call) => check_call(&call.callee, &call.arguments, ctx),
            _ => {}
        }
    }
}

/// Checks `RegExp("pattern", "flags")`, with or without `new`.
fn check_call<'a>(callee: &Expression<'a>, arguments: &[Argument<'a>], ctx: &LintContext<'a>) {
    let Expression::Identifier(identifier) = callee.without_parentheses() else { return };
    if identifier.name != "RegExp" {
        return;
    }
    let Some(Expression::StringLiteral(pattern)) = arguments
        .first()
        .and_then(|first| first.as_expression())
        .map(Expression::without_parentheses)
    else {
        return;
    };
    let flags = arguments.get(1).and_then(|second| second.as_expression());
    let flags = match flags.map(Expression::without_parentheses) {
        Some(Expression::StringLiteral(flags)) => flags.value.display().to_string(),
        _ => String::new(),
    };
    if has_both_unicode_flags(&flags) {
        return;
    }
    let flags = unicode_flag(&flags);
    let value = pattern.value.display().to_string();
    if control_characters(&value, flags.is_some()).is_empty()
        || !is_global_reference(identifier, ctx)
    {
        return;
    }
    check(&value, flags, true, pattern.span, ctx);
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoControlRegex>();
}
