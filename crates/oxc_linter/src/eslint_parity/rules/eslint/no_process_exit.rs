use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{identifier_name, property_name},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoProcessExit;



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calls to `process.exit()`.
    ///
    /// ### Why is this bad?
    ///
    /// `process.exit()` stops Node.js at once, before pending work finishes. A thrown error lets
    /// the caller react, and gives code that wraps the program a chance to clean up.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// process.exit(1);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// throw new Error("Something bad happened!");
    /// ```
    NoProcessExit,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow the use of `process.exit()`.",
);

impl Rule for NoProcessExit {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        // The original also reports `process[exit]()`
        if let Some(member) = call.callee.without_parentheses().as_member_expression()
            && identifier_name(member.object()) == Some("process")
            && property_name(member) == Some("exit")
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Don't use process.exit(); throw an error instead.")
                    .with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoProcessExit>();
}
