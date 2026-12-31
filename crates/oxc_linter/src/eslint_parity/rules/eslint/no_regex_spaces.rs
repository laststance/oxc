use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        js_text::{js_text, units},
        regexpp::{LATEST_ECMA_VERSION, Mode, parse_pattern},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRegexSpaces;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows more than one space in a row in a regular expression.
    ///
    /// ### Why is this bad?
    ///
    /// Spaces are hard to count. ` {2}` says how many are meant.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var re = /foo   bar/;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var re = /foo {3}bar/;
    /// ```
    NoRegexSpaces,
    eslint,
    restriction,
    fix,
    version = "1.100.0",
    short_description = "Disallow multiple spaces in regular expressions.",
);

/// The matches of `/( {2,})(?: [+*{?]|[^+*{?]|$)/gu` as start and length of the group.
fn space_runs(pattern: &[u16]) -> impl Iterator<Item = (usize, usize)> {
    let is_quantifier = |unit: u16| "+*{?".encode_utf16().any(|it| it == unit);
    let mut from = 0;
    std::iter::from_fn(move || {
        while from < pattern.len() {
            let start = from;
            let length =
                pattern[start..].iter().take_while(|unit| **unit == u16::from(b' ')).count();
            if length < 2 {
                from += 1;
                continue;
            }
            let next = start + length;
            if pattern.get(next).is_none_or(|unit| !is_quantifier(*unit)) {
                // The match takes the character behind the spaces with it
                from = next + 1;
                return Some((start, length));
            }
            // The last space belongs to the quantifier
            if length > 2 {
                from = next + 1;
                return Some((start, length - 1));
            }
            from = next;
        }
        None
    })
}

/// Reports the first run of spaces that is not inside of a character class.
///
/// @param span - The literal or call that the report points at.
/// @param literal - The literal that holds the pattern. The pattern starts behind its first
/// character.
/// @param raw - The pattern as the source has it.
fn check(pattern: &str, raw: &str, literal: Span, flags: &str, span: Span, ctx: &LintContext) {
    if !raw.contains("  ") {
        return;
    }
    let units = units(pattern);
    let Ok(parsed) = parse_pattern(&units, Mode::of(flags), LATEST_ECMA_VERSION) else { return };
    let outside_of_classes =
        |index: usize| parsed.classes.iter().all(|class| index < class.start || class.end <= index);
    let Some((index, length)) = space_runs(&units).find(|(index, _)| outside_of_classes(*index))
    else {
        return;
    };
    let diagnostic = OxcDiagnostic::warn(format!("Spaces are hard to count. Use {{{length}}}."))
        .with_label(span);
    // With escapes in a string, the places in the source are not the ones of the pattern
    if pattern != raw {
        ctx.diagnostic(diagnostic);
        return;
    }
    let mut seen = 0;
    let offset = raw
        .char_indices()
        .find(|(_, char)| {
            let found = seen >= index;
            seen += char.len_utf16();
            found
        })
        .map_or(raw.len(), |(offset, _)| offset);
    #[expect(clippy::cast_possible_truncation, reason = "a file is not larger than 4 GB")]
    let start = literal.start + 1 + offset as u32;
    #[expect(clippy::cast_possible_truncation, reason = "a file is not larger than 4 GB")]
    let range = Span::sized(start, length as u32);
    ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, format!(" {{{length}}}")));
}

/// Checks `RegExp("pattern", "flags")`, with or without `new`.
fn check_call<'a>(
    node: &AstNode<'a>,
    callee: &Expression<'a>,
    arguments: &[Argument<'a>],
    span: Span,
    ctx: &LintContext<'a>,
) {
    let Expression::Identifier(callee) = callee.without_parentheses() else { return };
    if callee.name != "RegExp" {
        return;
    }
    let string = |index: usize| match arguments.get(index)?.as_expression()?.without_parentheses() {
        Expression::StringLiteral(literal) => Some(literal),
        _ => None,
    };
    let Some(pattern) = string(0) else { return };
    let flags = match (arguments.len(), string(1)) {
        (0 | 1, _) => String::new(),
        (_, Some(flags)) => js_text(flags.value).into_owned(),
        // The flags cannot be known
        (_, None) => return,
    };
    let raw = ctx.source_range(pattern.span.shrink(1));
    if !raw.contains("  ") {
        return;
    }
    let scopes = ctx.scope_manager();
    let is_shadowed = scopes
        .variable_by_name(scopes.scope_of(node.id(), ctx), "RegExp")
        .is_some_and(|variable| !scopes.variables[variable].defs.is_empty());
    if !is_shadowed {
        check(&js_text(pattern.value), raw, pattern.span, &flags, span, ctx);
    }
}

impl Rule for NoRegexSpaces {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::RegExpLiteral(literal) => {
                let pattern = literal.regex.pattern.text.as_str();
                let flags = literal.regex.flags.to_inline_string();
                check(pattern, pattern, literal.span, flags.as_str(), literal.span, ctx);
            }
            AstKind::CallExpression(call) => {
                check_call(node, &call.callee, &call.arguments, call.span, ctx);
            }
            AstKind::NewExpression(call) => {
                check_call(node, &call.callee, &call.arguments, call.span, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRegexSpaces>();
}
