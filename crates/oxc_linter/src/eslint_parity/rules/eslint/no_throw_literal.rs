use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{ast_utils::could_be_error, eslint_a::is_global_reference},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoThrowLiteral;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `throw` with a value that cannot be an `Error` object.
    ///
    /// ### Why is this bad?
    ///
    /// Only an `Error` object knows where it was created. Code that catches a string or `undefined`
    /// has no stack trace to work with.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// throw "error";
    /// throw undefined;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// throw new Error("error");
    /// ```
    NoThrowLiteral,
    eslint,
    pedantic,
    version = "1.100.0",
    short_description = "Disallow throwing literals as exceptions.",
);

impl Rule for NoThrowLiteral {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ThrowStatement(statement) = node.kind() else { return };
        let message = if !could_be_error(&statement.argument) {
            "Expected an error object to be thrown."
        } else if let Expression::Identifier(id) = statement.argument.without_parentheses()
            && id.name == "undefined"
            && is_global_reference(ctx.scope_manager(), &id.name, id.node_id.get())
        {
            "Do not throw undefined."
        } else {
            return;
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(statement.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoThrowLiteral>();
}
