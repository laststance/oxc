use oxc_ast::{AstKind, ast::BindingIdentifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::scope_manager::ScopeIndex, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeDeclarationMerging;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a class and an interface with the same name in one place.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript makes one type of both, but nothing checks that the class has the members of the
    /// interface.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// interface User {
    ///   name: string;
    /// }
    ///
    /// class User {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// interface Named {
    ///   name: string;
    /// }
    ///
    /// class User implements Named {
    ///   name = '';
    /// }
    /// ```
    NoUnsafeDeclarationMerging,
    typescript,
    correctness,
    version = "1.100.0",
    short_description = "Disallow unsafe declaration merging.",
);

impl Rule for NoUnsafeDeclarationMerging {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Class(_) | AstKind::TSInterfaceDeclaration(_)) {
            return;
        }
        let scopes = ctx.scope_manager();
        match node.kind() {
            AstKind::Class(class) if class.is_declaration() => {
                // The name is in the scope around the class
                let outer = scopes.scopes[scopes.scope_of(node.id(), ctx)].upper;
                if let (Some(scope), Some(name)) = (outer, &class.id) {
                    check(
                        scope,
                        name,
                        |kind| matches!(kind, AstKind::TSInterfaceDeclaration(_)),
                        ctx,
                    );
                }
            }
            AstKind::TSInterfaceDeclaration(interface) => {
                let scope = scopes.scope_of(node.id(), ctx);
                check(
                    scope,
                    &interface.id,
                    |kind| matches!(kind, AstKind::Class(class) if class.is_declaration()),
                    ctx,
                );
            }
            _ => {}
        }
    }
}

fn check(
    scope: ScopeIndex,
    name: &BindingIdentifier<'_>,
    is_unsafe: impl Fn(AstKind<'_>) -> bool,
    ctx: &LintContext<'_>,
) {
    let scopes = ctx.scope_manager();
    let Some(variable) = scopes.variable_in(scope, name.name.as_str()) else { return };
    let definitions = &scopes.variables[variable].defs;
    if definitions.iter().any(|definition| is_unsafe(ctx.nodes().kind(definition.node))) {
        let message = "Unsafe declaration merging between classes and interfaces.";
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(name.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeDeclarationMerging>();
}
