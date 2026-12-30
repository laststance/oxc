use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNegatedInLhs;



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows negating the left operand of an `in` expression.
    ///
    /// ### Why is this bad?
    ///
    /// `!` binds stronger than `in`, so `!a in b` asks whether `b` has a key named `true` or
    /// `false`. Most code means `!(a in b)`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (!key in object) {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (!(key in object)) {
    /// }
    /// ```
    NoNegatedInLhs,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow negating the left operand in `in` expressions.",
);

impl Rule for NoNegatedInLhs {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(expression) = node.kind() else { return };
        if expression.operator == BinaryOperator::In
            && let Expression::UnaryExpression(left) = expression.left.without_parentheses()
            && left.operator == UnaryOperator::LogicalNot
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("The 'in' expression's left operand is negated.")
                    .with_label(expression.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNegatedInLhs>();
}
