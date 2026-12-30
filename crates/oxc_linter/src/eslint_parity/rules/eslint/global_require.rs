use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{context::LintContext, eslint_parity::utils::scope_manager::ScopeManager, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct GlobalRequire;

/// Whether a node of this kind may surround a `require()` call.
fn is_acceptable_parent(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::AssignmentExpression(_)
            | AstKind::VariableDeclarator(_)
            | AstKind::StaticMemberExpression(_)
            | AstKind::ComputedMemberExpression(_)
            | AstKind::PrivateFieldExpression(_)
            | AstKind::ExpressionStatement(_)
            | AstKind::CallExpression(_)
            | AstKind::ConditionalExpression(_)
            | AstKind::Program(_)
            | AstKind::VariableDeclaration(_)
            | AstKind::ChainExpression(_)
            // ESTree has no node for parentheses
            | AstKind::ParenthesizedExpression(_)
    )
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `require()` calls to be at the top level of a file.
    ///
    /// ### Why is this bad?
    ///
    /// `require()` loads a file synchronously. At the top level that happens once, when the program
    /// starts. Inside a function it can block at any time, and the dependency is easy to miss.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function readFile(filename, callback) {
    ///   var fs = require("fs");
    ///   fs.readFile(filename, callback);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var fs = require("fs");
    ///
    /// function readFile(filename, callback) {
    ///   fs.readFile(filename, callback);
    /// }
    /// ```
    GlobalRequire,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Require `require()` calls to be placed at top-level module scope.",
);

impl Rule for GlobalRequire {
    fn run_once(&self, ctx: &LintContext) {
        let mut scopes = None;
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let Expression::Identifier(callee) = call.callee.without_parentheses() else {
                continue;
            };
            if callee.name != "require"
                || ctx.nodes().ancestor_kinds(node.id()).all(is_acceptable_parent)
            {
                continue;
            }
            let scopes = scopes.get_or_insert_with(|| ScopeManager::new(ctx));
            let scope = scopes.scope_of(node.id(), ctx);
            // The original only looks at references that belong to the scope of the call
            let is_shadowed = scopes.scopes[scope]
                .references
                .iter()
                .map(|reference| &scopes.references[*reference])
                .find(|reference| reference.identifier.span == callee.span)
                .and_then(|reference| reference.resolved)
                .is_some_and(|variable| !scopes.variables[variable].defs.is_empty());
            if !is_shadowed {
                ctx.diagnostic(OxcDiagnostic::warn("Unexpected require().").with_label(call.span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GlobalRequire>();
}
