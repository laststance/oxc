use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{estree_nodes::identifier_name, scope_manager::ScopeManager},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUndefInit;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `undefined` as the first value of a variable.
    ///
    /// ### Why is this bad?
    ///
    /// A variable without a value is already `undefined`, so the assignment adds nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = undefined;
    /// let bar = undefined;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo;
    /// let bar;
    /// const baz = undefined;
    /// ```
    NoUndefInit,
    eslint,
    style,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow initializing variables to `undefined`.",
);

impl Rule for NoUndefInit {
    fn run_once(&self, ctx: &LintContext) {
        let mut scopes = None;
        for node in ctx.nodes() {
            let AstKind::VariableDeclarator(declarator) = node.kind() else { continue };
            let Some(init) = &declarator.init else { continue };
            let AstKind::VariableDeclaration(declaration) = ctx.nodes().parent_kind(node.id())
            else {
                continue;
            };
            if identifier_name(init) != Some("undefined")
                || !matches!(
                    declaration.kind,
                    VariableDeclarationKind::Var | VariableDeclarationKind::Let
                )
            {
                continue;
            }
            let scopes = scopes.get_or_insert_with(|| ScopeManager::new(ctx));
            let scope = scopes.scope_of(node.id(), ctx);
            let is_shadowed = scopes
                .variable_by_name(scope, "undefined")
                .is_some_and(|variable| !scopes.variables[variable].defs.is_empty());
            if is_shadowed {
                continue;
            }

            // The type is part of the name in ESTree
            let id_end = declarator
                .type_annotation
                .as_ref()
                .map_or(declarator.id.span().end, |annotation| annotation.span.end);
            let name = ctx.source_range(Span::new(declarator.id.span().start, id_end));
            let diagnostic = OxcDiagnostic::warn(format!(
                "It's not necessary to initialize '{name}' to undefined."
            ))
            .with_label(declarator.span);
            let last_token_start = match init {
                Expression::ParenthesizedExpression(init) => init.span.end - 1,
                _ => init.span().start,
            };
            // Without the value, `var` in a loop would keep the value of the last round
            if declaration.kind == VariableDeclarationKind::Var
                || !matches!(declarator.id, BindingPattern::BindingIdentifier(_))
                || ctx.semantic().has_comments_between(Span::new(id_end, last_token_start))
            {
                ctx.diagnostic(diagnostic);
            } else {
                ctx.diagnostic_with_fix(diagnostic, |fixer| {
                    fixer.delete_range(Span::new(id_end, declarator.span.end))
                });
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUndefInit>();
}
