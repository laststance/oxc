use oxc_ast::{AstKind, ast::FunctionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{estree_nodes::parent, scope_manager::ScopeKind},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferRestParams;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires rest parameters instead of `arguments`.
    ///
    /// ### Why is this bad?
    ///
    /// `arguments` is no array and lacks its methods. A rest parameter is one, and shows in the
    /// signature that the function takes any number of arguments.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo() {
    ///   bar(arguments);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo(...args) {
    ///   bar(args);
    /// }
    /// ```
    PreferRestParams,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Require rest parameters instead of `arguments`.",
);

impl Rule for PreferRestParams {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::IdentifierReference(id) = node.kind() else { return };
        if id.name != "arguments" {
            return;
        }
        // `arguments.length` and `arguments.callee` have no other spelling
        let object = match parent(node.id(), ctx).kind() {
            AstKind::StaticMemberExpression(member) => Some(&member.object),
            AstKind::PrivateFieldExpression(member) => Some(&member.object),
            _ => None,
        };
        if object.is_some_and(|object| object.without_parentheses().span() == id.span) {
            return;
        }
        let scopes = ctx.scope_manager();
        let scope = scopes.scope_of(node.id(), ctx);
        let Some(variable) = scopes.variable_by_name(scope, "arguments") else { return };
        let variable = &scopes.variables[variable];
        // Only the one that every function has on its own, not one that the code declares
        let block = scopes.scopes[variable.scope].block;
        let is_implicit = variable.identifiers.is_empty()
            && scopes.scopes[variable.scope].kind == ScopeKind::Function
            && matches!(
                ctx.nodes().kind(block),
                AstKind::Function(function) if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                )
            );
        if is_implicit
            && variable
                .references
                .iter()
                .any(|reference| scopes.references[*reference].identifier.node == node.id())
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Use the rest parameters instead of 'arguments'.")
                    .with_label(id.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferRestParams>();
}
