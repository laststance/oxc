use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct DefaultCaseLast;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the `default` clause of a `switch` statement to be the last clause.
    ///
    /// ### Why is this bad?
    ///
    /// Readers look for `default` at the end. A clause in the middle is easy to miss, and code
    /// that falls through it behaves in a way that few expect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// switch (foo) {
    ///   default:
    ///     bar();
    ///     break;
    ///   case 1:
    ///     baz();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// switch (foo) {
    ///   case 1:
    ///     baz();
    ///     break;
    ///   default:
    ///     bar();
    /// }
    /// ```
    DefaultCaseLast,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Enforce `default` clauses in `switch` statements to be last.",
);

impl Rule for DefaultCaseLast {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SwitchStatement(statement) = node.kind() else { return };
        // Only the first `default` counts, although a second one is a syntax error
        let Some(index) = statement.cases.iter().position(|case| case.test.is_none()) else {
            return;
        };
        if index + 1 != statement.cases.len() {
            ctx.diagnostic(
                OxcDiagnostic::warn("Default clause should be the last clause.")
                    .with_label(statement.cases[index].span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultCaseLast>();
}
