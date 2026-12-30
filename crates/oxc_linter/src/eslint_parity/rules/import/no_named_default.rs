use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{import::Original, import_module::name_of},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedDefault;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import { default as a }`.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript has a shorter form for it, which readers expect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { default as a } from "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoNamedDefault,
    import,
    style,
    version = "1.100.0",
    short_description = "Require the short form of a default import.",
);

impl Rule for NoNamedDefault {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_named_default.rs` runs it too.
pub fn check(ctx: &LintContext, _original: Original) {
    for node in ctx.nodes().iter() {
        let AstKind::ImportDeclaration(import) = node.kind() else { continue };
        for specifier in import.specifiers.iter().flatten() {
            if let ImportDeclarationSpecifier::ImportSpecifier(specifier) = specifier
                && !specifier.import_kind.is_type()
                && name_of(&specifier.imported) == "default"
            {
                let name = &specifier.local.name;
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!("Use default import syntax to import '{name}'."))
                        .with_label(specifier.local.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedDefault>();
}
