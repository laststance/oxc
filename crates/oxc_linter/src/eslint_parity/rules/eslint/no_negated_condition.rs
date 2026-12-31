use oxc_ast::{
    AstKind,
    ast::{Expression, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNegatedCondition;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a negated condition when there is an `else` branch.
    ///
    /// ### Why is this bad?
    ///
    /// Swapping the branches removes the negation and reads more easily.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (!a) { b(); } else { c(); }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (a) { c(); } else { b(); }
    /// ```
    NoNegatedCondition,
    eslint,
    pedantic,
    version = "1.100.0",
    short_description = "Disallow negated conditions.",
);

/// Whether the condition is `!a`, `a != b` or `a !== b`.
fn is_negated(test: &Expression) -> bool {
    match test.without_parentheses() {
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::LogicalNot,
        Expression::BinaryExpression(binary) => {
            matches!(binary.operator, BinaryOperator::Inequality | BinaryOperator::StrictInequality)
        }
        _ => false,
    }
}

fn report(span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn("Unexpected negated condition.").with_label(span));
}

impl Rule for NoNegatedCondition {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::IfStatement(statement) => {
                // An `else if` chain cannot be swapped
                if statement
                    .alternate
                    .as_ref()
                    .is_some_and(|alternate| !matches!(alternate, Statement::IfStatement(_)))
                    && is_negated(&statement.test)
                {
                    report(statement.span, ctx);
                }
            }
            AstKind::ConditionalExpression(expression) if is_negated(&expression.test) => {
                report(expression.span, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNegatedCondition>();
}
