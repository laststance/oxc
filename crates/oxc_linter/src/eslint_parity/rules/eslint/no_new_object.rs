use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{estree_nodes::identifier_name, scope_manager::ScopeManager},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNewObject;



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `new Object()`.
    ///
    /// ### Why is this bad?
    ///
    /// The literal `{}` says the same in less code, and nobody can replace what it means.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var myObject = new Object();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var myObject = {};
    /// ```
    NoNewObject,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow `Object` constructors.",
);

impl Rule for NoNewObject {
    fn run_once(&self, ctx: &LintContext) {
        let mut scopes = None;
        for node in ctx.nodes() {
            let AstKind::NewExpression(expression) = node.kind() else { continue };
            if identifier_name(&expression.callee) != Some("Object") {
                continue;
            }
            let scopes = scopes.get_or_insert_with(|| ScopeManager::new(ctx));
            let scope = scopes.scope_of(node.id(), ctx);
            let is_shadowed = scopes
                .variable_by_name(scope, "Object")
                .is_some_and(|variable| !scopes.variables[variable].identifiers.is_empty());
            if !is_shadowed {
                ctx.diagnostic(
                    OxcDiagnostic::warn("The object literal notation {} is preferable.")
                        .with_label(expression.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNewObject>();
}
