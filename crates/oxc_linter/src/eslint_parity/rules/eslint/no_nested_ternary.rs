use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNestedTernary;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `a ? b : c` as one of the two results of another `a ? b : c`.
    ///
    /// ### Why is this bad?
    ///
    /// It is hard to see which result belongs to which condition.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const size = isBig ? "l" : isSmall ? "s" : "m";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const size = isBig ? "l" : "m";
    /// ```
    NoNestedTernary,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow nested ternary expressions.",
);

impl Rule for NoNestedTernary {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ConditionalExpression(ternary) = node.kind() else { return };
        let is_nested = [&ternary.consequent, &ternary.alternate].into_iter().any(|result| {
            matches!(result.without_parentheses(), Expression::ConditionalExpression(_))
        });
        if is_nested {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not nest ternary expressions.").with_label(ternary.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNestedTernary>();
}
