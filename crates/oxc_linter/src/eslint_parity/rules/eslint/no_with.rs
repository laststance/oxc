use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoWith;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `with` statements.
    ///
    /// ### Why is this bad?
    ///
    /// Inside of `with (object)`, a reader cannot tell whether a name is a variable or a property
    /// of the object. Strict mode does not allow the statement at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// with (point) {
    ///   distance = Math.sqrt(x * x + y * y);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const distance = Math.sqrt(point.x ** 2 + point.y ** 2);
    /// ```
    NoWith,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `with` statements.",
);

impl Rule for NoWith {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::WithStatement(statement) = node.kind() {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unexpected use of 'with' statement.")
                    // The keyword
                    .with_label(Span::sized(statement.span.start, 4)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWith>();
}
