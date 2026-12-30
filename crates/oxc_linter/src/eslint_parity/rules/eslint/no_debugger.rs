use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoDebugger;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the use of `debugger`.
    ///
    /// ### Why is this bad?
    ///
    /// The `debugger` statement stops a browser or an editor at that line. Production code should
    /// not contain it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function isTruthy(x) {
    ///   debugger;
    ///   return Boolean(x);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function isTruthy(x) {
    ///   return Boolean(x);
    /// }
    /// ```
    NoDebugger,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow the use of `debugger`.",
);

impl Rule for NoDebugger {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::DebuggerStatement(statement) = node.kind() {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected 'debugger' statement.").with_label(statement.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDebugger>();
}
