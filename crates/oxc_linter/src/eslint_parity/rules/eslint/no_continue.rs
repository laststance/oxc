use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoContinue;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `continue`.
    ///
    /// ### Why is this bad?
    ///
    /// A jump back to the loop test hides the flow of a loop body. An `if` says the same.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (const x of items) {
    ///   if (!x) continue;
    ///   use(x);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (const x of items) {
    ///   if (x) use(x);
    /// }
    /// ```
    NoContinue,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow `continue` statements.",
);

impl Rule for NoContinue {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::ContinueStatement(statement) = node.kind() {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected use of continue statement.")
                    .with_label(statement.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoContinue>();
}
