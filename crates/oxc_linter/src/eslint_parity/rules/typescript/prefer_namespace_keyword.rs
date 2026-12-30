use oxc_ast::{AstKind, ast::TSNamespaceDeclarationKind};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct PreferNamespaceKeyword;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `namespace` instead of `module` to declare a TypeScript namespace.
    ///
    /// ### Why is this bad?
    ///
    /// `module` reads like an ECMAScript module, which this is not.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// module Example {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// namespace Example {}
    /// declare module 'foo' {}
    /// ```
    PreferNamespaceKeyword,
    typescript,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Require using `namespace` keyword over `module` keyword.",
);

impl Rule for PreferNamespaceKeyword {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::TSNamespaceDeclaration(declaration) = node.kind() else { return };
        // `B` in `A.B` has a dot in front of it, not the keyword
        if declaration.kind != TSNamespaceDeclarationKind::Module
            || matches!(ctx.nodes().parent_kind(node.id()), AstKind::TSNamespaceDeclaration(_))
        {
            return;
        }
        let Some(keyword) = ctx.source_code().token_before(declaration.id.span.start) else {
            return;
        };
        ctx.diagnostic_with_fix(
            OxcDiagnostic::warn(
                "Use 'namespace' instead of 'module' to declare custom TypeScript modules.",
            )
            .with_label(declaration.span),
            |fixer| fixer.replace(keyword.span(), "namespace"),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferNamespaceKeyword>();
}
