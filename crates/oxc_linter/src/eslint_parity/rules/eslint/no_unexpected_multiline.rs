use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::BinaryOperator;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoUnexpectedMultiline;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a line that JavaScript joins to the line before, although it looks like a new
    /// statement.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript only adds a missing semicolon where the code would not work without it. A line
    /// that starts with `(`, `[`, a template literal or a regular expression goes on with the
    /// statement above it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const name = first
    /// (last || "").trim();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const name = first;
    /// (last || "").trim();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    NoUnexpectedMultiline,
    eslint,
    suspicious,
    tokens,
    version = "1.100.0",
    short_description = "Disallow confusing multiline expressions.",
);

/// Reports the token after `expression` if a line break separates them.
fn check_for_break_after(expression: &Expression, message: &'static str, ctx: &LintContext) {
    let source_code = ctx.source_code();
    let end = expression.without_parentheses().span().end;
    // The parentheses around the expression belong to it
    let Some(open) = source_code.find_token_after(end, |token| token.kind() != Kind::RParen) else {
        return;
    };
    let Some(before) = source_code.token_before(open.start()) else { return };
    if !source_code.is_same_line(before.end(), open.start()) {
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(open.span()));
    }
}

impl Rule for NoUnexpectedMultiline {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ComputedMemberExpression(member) if !member.optional => {
                check_for_break_after(
                    &member.object,
                    "Unexpected newline between object and [ of property access.",
                    ctx,
                );
            }
            AstKind::CallExpression(call) if !call.arguments.is_empty() && !call.optional => {
                check_for_break_after(
                    &call.callee,
                    "Unexpected newline between function and ( of function call.",
                    ctx,
                );
            }
            AstKind::TaggedTemplateExpression(tagged) => {
                let source_code = ctx.source_code();
                let start = tagged.quasi.span.start;
                let Some(before) = source_code.token_before(start) else { return };
                if !source_code.is_same_line(before.end(), start) {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(
                            "Unexpected newline between template tag and template literal.",
                        )
                        .with_label(Span::sized(start, 1)),
                    );
                }
            }
            // `a / b / c`, where the second line could start with a regular expression
            AstKind::BinaryExpression(outer) if outer.operator == BinaryOperator::Division => {
                let Expression::BinaryExpression(inner) = outer.left.without_parentheses() else {
                    return;
                };
                if inner.operator != BinaryOperator::Division {
                    return;
                }
                let source_code = ctx.source_code();
                let Some(slash) = source_code.token_after_of(inner.span.end, Kind::Slash) else {
                    return;
                };
                let Some(after) = source_code.token_after(slash.end()) else { return };
                let looks_like_flags = || {
                    source_code.value(after).bytes().all(|byte| {
                        matches!(byte, b'd' | b'g' | b'i' | b'm' | b's' | b'u' | b'v' | b'y')
                    })
                };
                if slash.end() == after.start() && looks_like_flags() {
                    check_for_break_after(
                        &inner.left,
                        "Unexpected newline between numerator and division operator.",
                        ctx,
                    );
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnexpectedMultiline>();
}
