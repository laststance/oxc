use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoTernary;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the conditional operator `a ? b : c`.
    ///
    /// ### Why is this bad?
    ///
    /// Some teams find it harder to read than an `if` statement, most of all when it is nested.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const label = isOpen ? "Close" : "Open";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let label = "Open";
    /// if (isOpen) {
    ///   label = "Close";
    /// }
    /// ```
    NoTernary,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow ternary operators.",
);

impl Rule for NoTernary {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::ConditionalExpression(expression) = node.kind() {
            ctx.diagnostic(
                OxcDiagnostic::warn("Ternary operator used.").with_label(expression.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTernary>();
}
