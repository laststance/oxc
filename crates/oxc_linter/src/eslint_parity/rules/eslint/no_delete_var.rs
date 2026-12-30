use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::operator::UnaryOperator;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoDeleteVar;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `delete` on a variable.
    ///
    /// ### Why is this bad?
    ///
    /// `delete` removes properties. On a variable it does nothing or throws in strict mode.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var x;
    /// delete x;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// delete object.x;
    /// ```
    NoDeleteVar,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow deleting variables.",
);

impl Rule for NoDeleteVar {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator == UnaryOperator::Delete
            && matches!(unary.argument.without_parentheses(), Expression::Identifier(_))
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Variables should not be deleted.").with_label(unary.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDeleteVar>();
}
