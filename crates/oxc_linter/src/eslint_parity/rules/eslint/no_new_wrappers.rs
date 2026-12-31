use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoNewWrappers;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `new` with `String`, `Number` and `Boolean`.
    ///
    /// ### Why is this bad?
    ///
    /// The result is an object, not a string, number or boolean. `new Boolean(false)` is truthy.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var stringObject = new String("Hello world");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var text = String(someValue);
    /// ```
    NoNewWrappers,
    eslint,
    pedantic,
    version = "1.100.0",
    short_description =
        "Disallow `new` operators with the `String`, `Number`, and `Boolean` objects.",
);

impl Rule for NoNewWrappers {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NewExpression(expression) = node.kind() else { return };
        let Expression::Identifier(id) = expression.callee.without_parentheses() else { return };
        let name = id.name.as_str();
        if !matches!(name, "String" | "Number" | "Boolean") {
            return;
        }
        let scopes = ctx.scope_manager();
        // The name must be the built-in one, which the code does not declare
        if scopes
            .variable_by_name(scopes.scope_of(node.id(), ctx), name)
            .is_some_and(|variable| scopes.variables[variable].identifiers.is_empty())
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Do not use {name} as a constructor."))
                    .with_label(expression.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNewWrappers>();
}
