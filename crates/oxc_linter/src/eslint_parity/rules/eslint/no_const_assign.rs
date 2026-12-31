use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::modifying_references,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoConstAssign;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assigning to `const`, `using` and `await using` variables.
    ///
    /// ### Why is this bad?
    ///
    /// The assignment throws a `TypeError` when it runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const a = 0;
    /// a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let a = 0;
    /// a = 1;
    /// ```
    NoConstAssign,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow reassigning `const` variables.",
);

impl Rule for NoConstAssign {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if !(declaration.kind.is_const() || declaration.kind.is_using()) {
            return;
        }
        let scopes = ctx.scope_manager();
        for variable in scopes.declared_variables(node.id()) {
            for reference in modifying_references(scopes, *variable) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("'{}' is constant.", reference.identifier.name))
                        .with_label(reference.identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConstAssign>();
}
