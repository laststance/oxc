use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::modifying_references,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoExAssign;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assigning to the parameter of a `catch` clause.
    ///
    /// ### Why is this bad?
    ///
    /// The new value hides the error that was thrown.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// try {} catch (e) { e = 10; }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// try {} catch (e) { const code = 10; }
    /// ```
    NoExAssign,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow reassigning exceptions in `catch` clauses.",
);

impl Rule for NoExAssign {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CatchClause(clause) = node.kind() else { return };
        // `catch {` declares nothing
        if clause.param.is_none() {
            return;
        }
        let scopes = ctx.scope_manager();
        for variable in scopes.declared_variables(node.id()) {
            for reference in modifying_references(scopes, *variable) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Do not assign to the exception parameter.")
                        .with_label(reference.identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExAssign>();
}
