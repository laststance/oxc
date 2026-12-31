use oxc_ast::{AstKind, ast::ImportDeclarationSpecifier};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original, import_exported::Module, import_file::ImportContext, js_text::js_text,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Default;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default import from a module that has no default export.
    ///
    /// ### Why is this bad?
    ///
    /// The import is `undefined`, or the program does not start at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import a from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export const value = 1;
    /// import { value } from "./a";
    /// ```
    Default,
    import,
    correctness,
    version = "1.100.0",
    short_description = "Require that a default import has a default export behind it.",
);

impl Rule for Default {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/default.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let imports = ImportContext::new(ctx, original);
    for node in ctx.nodes().iter() {
        let AstKind::ImportDeclaration(import) = node.kind() else { continue };
        let default = import.specifiers.iter().flatten().find_map(|specifier| match specifier {
            ImportDeclarationSpecifier::ImportDefaultSpecifier(specifier) => Some(specifier),
            _ => None,
        });
        let Some(default) = default else { continue };
        let Some(module) = imports.module_without_error(&import.source) else { continue };
        if let Module::ImportX(info) = &module
            && !info.is_module
            && imports.may_be_common_js(&info.path)
        {
            continue;
        }
        if module.get("default", &imports).is_missing() {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "No default export found in imported module \"{}\".",
                    js_text(import.source.value)
                ))
                .with_label(default.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Default>();
}
