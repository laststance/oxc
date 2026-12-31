use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{skip_chain_to_member, static_member_name},
        scope_manager::{ScopeIndex, ScopeKind, ScopeManager},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAlert;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `alert`, `confirm` and `prompt`.
    ///
    /// ### Why is this bad?
    ///
    /// These browser dialogs stop the page, cannot be styled, and are often left over from
    /// debugging.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// alert("here!");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// customAlert("Something happened!");
    /// ```
    NoAlert,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow the use of `alert`, `confirm`, and `prompt`.",
);

/// Whether the name is one of the three dialogs.
fn is_prohibited(name: &str) -> bool {
    matches!(name, "alert" | "confirm" | "prompt")
}

/// Whether the code declares the name that is read at `span`.
///
/// The original only looks at references of the scope around the call. A `switch` value belongs to
/// the scope outside, so it never counts as shadowed.
fn is_shadowed(scope: ScopeIndex, span: Span, scopes: &ScopeManager) -> bool {
    let mut references = scopes.scopes[scope]
        .references
        .iter()
        .map(|reference| &scopes.references[*reference])
        .filter(|reference| reference.identifier.span == span);
    let (Some(reference), None) = (references.next(), references.next()) else { return false };
    reference.resolved.is_some_and(|variable| !scopes.variables[variable].defs.is_empty())
}

/// Whether the object of a member call is `window`, `globalThis`, or a `this` that means them.
fn is_global_object(object: &Expression, scope: ScopeIndex, scopes: &ScopeManager) -> bool {
    match object.without_parentheses() {
        Expression::ThisExpression(_) => scopes.scopes[scope].kind == ScopeKind::Global,
        Expression::Identifier(id) => {
            let is_known = id.name == "window"
                || (id.name == "globalThis"
                    && scopes.variable_by_name(scope, "globalThis").is_some());
            is_known && !is_shadowed(scope, id.span, scopes)
        }
        _ => false,
    }
}

impl Rule for NoAlert {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let scope_of = |node: NodeId| {
            let scopes = ctx.scope_manager();
            (scopes, scopes.scope_of(node, ctx))
        };
        let name = if let Some(member) = skip_chain_to_member(&call.callee) {
            let Some(name) = static_member_name(member).filter(|name| is_prohibited(name)) else {
                return;
            };
            let (scopes, scope) = scope_of(node.id());
            if !is_global_object(member.object(), scope, scopes) {
                return;
            }
            name
        } else {
            let Expression::Identifier(id) = call.callee.without_parentheses() else { return };
            if !is_prohibited(&id.name) {
                return;
            }
            let (scopes, scope) = scope_of(node.id());
            if is_shadowed(scope, id.span(), scopes) {
                return;
            }
            id.name.to_string()
        };
        ctx.diagnostic(OxcDiagnostic::warn(format!("Unexpected {name}.")).with_label(call.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAlert>();
}
