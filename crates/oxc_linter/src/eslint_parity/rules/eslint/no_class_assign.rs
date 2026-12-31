use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::modifying_references,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoClassAssign;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assigning to the name of a class.
    ///
    /// ### Why is this bad?
    ///
    /// It is most often a mistake, and inside the class it throws.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class A {}
    /// A = 0;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let A = class {};
    /// A = 0;
    /// ```
    NoClassAssign,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow reassigning class members.",
);

impl Rule for NoClassAssign {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Class(_)) {
            return;
        }
        let scopes = ctx.scope_manager();
        // A declaration has one variable outside and one inside of the class
        for variable in scopes.declared_variables(node.id()) {
            for reference in modifying_references(scopes, *variable) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("'{}' is a class.", reference.identifier.name))
                        .with_label(reference.identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoClassAssign>();
}
