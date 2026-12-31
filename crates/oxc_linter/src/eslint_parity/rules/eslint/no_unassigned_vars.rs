use oxc_ast::{
    AstKind,
    ast::{BindingPattern, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoUnassignedVars;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a `let` or `var` that the code reads but never gives a value.
    ///
    /// ### Why is this bad?
    ///
    /// Such a variable is always `undefined`. Mostly the assignment is missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// let status;
    /// if (status === "ready") {
    ///   start();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let status;
    /// status = getStatus();
    /// if (status === "ready") {
    ///   start();
    /// }
    /// ```
    NoUnassignedVars,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `let` or `var` variables that are read but never assigned.",
);

/// Whether the node is a namespace or module with `declare`.
fn is_declare_module(kind: AstKind) -> bool {
    match kind {
        AstKind::TSNamespaceDeclaration(module) => module.declare,
        AstKind::TSExternalModuleDeclaration(module) => module.declare,
        AstKind::TSGlobalDeclaration(module) => module.declare,
        _ => false,
    }
}

/// Whether the original thinks that it is inside of a `declare` module.
///
/// It forgets that when an inner `declare` module ends.
fn is_inside_declare_module<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let nodes = ctx.nodes();
    let Some(module) = nodes.ancestors(node.id()).find(|around| is_declare_module(around.kind()))
    else {
        return false;
    };
    let ids = module.id().index() + 1..node.id().index();
    !nodes
        .iter()
        .skip(ids.start)
        .take(ids.len())
        .any(|inner| is_declare_module(inner.kind()) && inner.span().end <= node.span().start)
}

impl Rule for NoUnassignedVars {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclarator(declarator) = node.kind() else { return };
        let BindingPattern::BindingIdentifier(id) = &declarator.id else { return };
        if declarator.init.is_some() {
            return;
        }
        let AstKind::VariableDeclaration(declaration) = ctx.nodes().parent_kind(node.id()) else {
            return;
        };
        if declaration.kind == VariableDeclarationKind::Const
            || declaration.declare
            || (ctx.source_type().is_typescript() && is_inside_declare_module(node, ctx))
        {
            return;
        }
        let scopes = ctx.scope_manager();
        let Some(variable) = scopes.declared_variables(node.id()).first() else { return };
        let mut has_read = false;
        for reference in &scopes.variables[*variable].references {
            let reference = &scopes.references[*reference];
            if reference.is_write {
                return;
            }
            has_read |= reference.is_read;
        }
        // `no-unused-vars` reports a variable that nothing reads
        if has_read {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "'{}' is always 'undefined' because it's never assigned.",
                    id.name
                ))
                .with_label(declarator.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnassignedVars>();
}
