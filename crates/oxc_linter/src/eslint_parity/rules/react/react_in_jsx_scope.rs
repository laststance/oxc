use rustc_hash::FxHashMap;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{react::pragma, react_jsx::variable_in_context},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ReactInJsxScope;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `React` to be in scope where JSX is used.
    ///
    /// ### Why is this bad?
    ///
    /// The classic JSX transform turns JSX into calls of `React.createElement`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// var a = <a />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import React from "react";
    /// var a = <a />;
    /// ```
    ReactInJsxScope,
    react,
    suspicious,
    version = "1.100.0",
    short_description = "Require `React` in scope when using JSX.",
);

impl Rule for ReactInJsxScope {
    fn run_once(&self, ctx: &LintContext) {
        let pragma = pragma(ctx);
        // All elements that start in one scope see the same variables
        let mut in_scope = FxHashMap::default();
        for node in ctx.nodes() {
            let span = match node.kind() {
                AstKind::JSXOpeningElement(element) => element.span,
                AstKind::JSXFragment(fragment) => fragment.opening_fragment.span,
                _ => continue,
            };
            let scopes = ctx.scope_manager();
            let is_found = *in_scope.entry(scopes.scope_of(node.id(), ctx)).or_insert_with(|| {
                variable_in_context(scopes, node.id(), pragma, ctx).is_some()
                    // A global such as `Object` that the code does not declare
                    || scopes.has_undeclared_global(pragma, ctx)
            });
            if !is_found {
                let message = format!("'{pragma}' must be in scope when using JSX");
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ReactInJsxScope>();
}
