use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{is_global_reference, skip_chain_to_member, static_member_name},
        eslint_blocks::can_tokens_be_adjacent,
        js_text::js_trim,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferNumericLiterals;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `0b`, `0o` and `0x` literals instead of `parseInt()` on a string.
    ///
    /// ### Why is this bad?
    ///
    /// The literal is shorter and needs no call when the program runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const mask = parseInt("111110111", 2);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const mask = 0b111110111;
    /// ```
    PreferNumericLiterals,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow `parseInt()` in favor of binary, octal and hexadecimal literals.",
);

/// Whether the callee is the global `parseInt` or `Number.parseInt`.
fn is_parse_int<'a>(callee: &Expression<'a>, ctx: &LintContext<'a>) -> bool {
    if let Expression::Identifier(id) = callee.without_parentheses() {
        return id.name == "parseInt"
            && is_global_reference(ctx.scope_manager(), "parseInt", id.node_id());
    }
    let Some(member) = skip_chain_to_member(callee) else { return false };
    let Expression::Identifier(object) = member.object().without_parentheses() else {
        return false;
    };
    object.name == "Number"
        && static_member_name(member).is_some_and(|name| name == "parseInt")
        && is_global_reference(ctx.scope_manager(), "Number", object.node_id())
}

/// The literal that has the same value, if the whole string is digits of the radix.
fn literal_of(text: &str, radix: u32, prefix: &str) -> Option<String> {
    let rest = text.trim_start_matches(|digit: char| digit.is_digit(radix));
    // `Number()` also accepts blanks at the end
    (rest.len() < text.len() && js_trim(rest).is_empty()).then(|| format!("{prefix}{text}"))
}

/// The fixed text, with a space wherever the literal would grow into a neighbor.
fn spaced(replacement: &str, span: Span, ctx: &LintContext) -> String {
    let source_code = ctx.source_code();
    let number = Kind::Decimal;
    let needs_before = source_code.token_before(span.start).is_some_and(|before| {
        before.end() == span.start
            && !can_tokens_be_adjacent(
                before.kind(),
                source_code.value(before),
                Some(number),
                replacement,
            )
    });
    let needs_after = source_code.token_after(span.end).is_some_and(|after| {
        after.start() == span.end
            && !can_tokens_be_adjacent(
                number,
                replacement,
                Some(after.kind()),
                source_code.value(after),
            )
    });
    let prefix = if needs_before { " " } else { "" };
    let suffix = if needs_after { " " } else { "" };
    format!("{prefix}{replacement}{suffix}")
}

impl Rule for PreferNumericLiterals {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let [text, radix] = call.arguments.as_slice() else { return };
        let (Some(text), Some(radix)) = (text.as_expression(), radix.as_expression()) else {
            return;
        };
        let text = match text.without_parentheses() {
            Expression::StringLiteral(literal) => literal.value.as_str(),
            Expression::TemplateLiteral(literal) if literal.expressions.is_empty() => {
                literal.single_quasi().and_then(JSStr::as_str)
            }
            _ => return,
        };
        let Expression::NumericLiteral(radix) = radix.without_parentheses() else { return };
        let (radix, system, prefix) = match radix.value {
            2.0 => (2, "binary", "0b"),
            8.0 => (8, "octal", "0o"),
            16.0 => (16, "hexadecimal", "0x"),
            _ => return,
        };
        if !is_parse_int(&call.callee, ctx) {
            return;
        }
        let function = ctx.source_range(call.callee.without_parentheses().span());
        let diagnostic =
            OxcDiagnostic::warn(format!("Use {system} literals instead of {function}()."))
                .with_label(call.span);
        let replacement = text.and_then(|text| literal_of(text, radix, prefix));
        match replacement {
            Some(replacement) if ctx.source_code().comments_in(call.span).is_empty() => {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.replace(call.span, spaced(&replacement, call.span, ctx))
                });
            }
            _ => ctx.diagnostic(diagnostic),
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferNumericLiterals>();
}
