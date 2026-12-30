use oxc_ast::{
    AstKind,
    ast::{BinaryExpression, BinaryOperator, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_tokens::is_token_on_same_line,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessConcat;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `+` between two strings that are written out on the same line.
    ///
    /// ### Why is this bad?
    ///
    /// One string says the same.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const text = "Hello, " + "world";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const text = "Hello, world";
    /// const greeting = "Hello, " + name;
    /// ```
    NoUselessConcat,
    eslint,
    suspicious,
    tokens,
    version = "1.100.0",
    short_description = "Disallow unnecessary concatenation of literals or template literals.",
);

fn as_concatenation<'n, 'a>(expression: &'n Expression<'a>) -> Option<&'n BinaryExpression<'a>> {
    match expression {
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            Some(binary)
        }
        _ => None,
    }
}

fn is_string(expression: &Expression) -> bool {
    matches!(expression, Expression::StringLiteral(_) | Expression::TemplateLiteral(_))
}

impl Rule for NoUselessConcat {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        if binary.operator != BinaryOperator::Addition {
            return;
        }
        // The two values right next to the sign, also in `name + "a" + "b"`
        let mut left = binary.left.without_parentheses();
        while let Some(inner) = as_concatenation(left) {
            left = inner.right.without_parentheses();
        }
        let mut right = binary.right.without_parentheses();
        while let Some(inner) = as_concatenation(right) {
            right = inner.left.without_parentheses();
        }
        if !is_string(left) || !is_string(right) {
            return;
        }
        let source_code = ctx.source_code();
        if !is_token_on_same_line(&source_code, left.span(), right.span()) {
            return;
        }
        if let Some(sign) = source_code.token_after_of(left.span().end, Kind::Plus) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected string concatenation of literals.")
                    .with_label(sign.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessConcat>();
}
