use oxc_ast::{AstKind, ast::BindingPattern};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoAssignModuleVariable;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows declaring a variable named `module`.
    ///
    /// ### Why is this bad?
    ///
    /// Bundlers use `module`, and code that replaces it breaks.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// let module = {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let myModule = {};
    /// ```
    NoAssignModuleVariable,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow a variable named `module`.",
);

impl Rule for NoAssignModuleVariable {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if !declaration.declarations.iter().any(|declarator| {
            matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.name == "module")
        }) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Do not assign to the variable `module`. See: https://nextjs.org/docs/messages/no-assign-module-variable",
            )
            .with_label(declaration.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAssignModuleVariable>();
}
