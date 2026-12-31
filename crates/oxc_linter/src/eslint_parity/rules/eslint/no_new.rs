use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNew;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `new` expression as a statement of its own.
    ///
    /// ### Why is this bad?
    ///
    /// The object is thrown away, so the constructor only runs for its side effects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// new Thing();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var thing = new Thing();
    /// ```
    NoNew,
    eslint,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow `new` operators outside of assignments or comparisons.",
);

impl Rule for NoNew {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ExpressionStatement(statement) = node.kind() else { return };
        if matches!(statement.expression.without_parentheses(), Expression::NewExpression(_)) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not use 'new' for side effects.")
                    .with_label(statement.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNew>();
}
