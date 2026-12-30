use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{import::Original, scope_manager::ScopeKind},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAmd;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `require([…], …)` and `define([…], …)` at the top of a file.
    ///
    /// ### Why is this bad?
    ///
    /// AMD is an old format for modules. `import` works everywhere without a library.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// define(["a"], function (a) {});
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoAmd,
    import,
    restriction,
    version = "1.100.0",
    short_description = "Disallow AMD `require` and `define`.",
);

impl Rule for NoAmd {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_amd.rs` runs it too.
pub fn check(ctx: &LintContext, _original: Original) {
    for node in ctx.nodes().iter() {
        let AstKind::CallExpression(call) = node.kind() else { continue };
        let Expression::Identifier(name) = call.callee.without_parentheses() else { continue };
        let name = name.name.as_str();
        let [modules, _] = call.arguments.as_slice() else { continue };
        let modules = modules.as_expression().map(Expression::without_parentheses);
        if matches!(name, "require" | "define")
            && matches!(modules, Some(Expression::ArrayExpression(_)))
            && is_at_top(node.id(), ctx)
        {
            let message = format!("Expected imports instead of AMD {name}().");
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(call.span));
        }
    }
}

/// Whether a node is in the scope of the module itself.
fn is_at_top(node: oxc_semantic::NodeId, ctx: &LintContext) -> bool {
    let manager = ctx.scope_manager();
    manager.scopes[manager.scope_of(node, ctx)].kind == ScopeKind::Module
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAmd>();
}
