use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_module,
        import::Original,
        import_module::name_of,
        import_statements::{NamedExport, is_in_module_block},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedExport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports named exports.
    ///
    /// ### Why is this bad?
    ///
    /// A project can decide that each file has one purpose and one default export. A named export
    /// breaks that agreement.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default 1;
    /// ```
    NoNamedExport,
    import,
    restriction,
    version = "1.100.0",
    short_description = "Disallow named exports.",
);

impl Rule for NoNamedExport {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_named_export.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    if !is_module(ctx) {
        return;
    }
    let is_import_x = original == Original::ImportX;
    for node in ctx.nodes().iter() {
        let span = if let AstKind::ExportAllDeclaration(export) = node.kind() {
            let is_default = export.exported.as_ref().is_some_and(|it| name_of(it) == "default");
            if is_default && is_import_x {
                continue;
            }
            export.span
        } else {
            let Some(export) = NamedExport::new(node.kind()) else { continue };
            let is_default = |name: &str| name == "default";
            let has_name = export.specifiers.is_empty()
                || export.specifiers.iter().any(|it| !is_default(&name_of(&it.exported)));
            if !has_name {
                continue;
            }
            export.span
        };
        if !is_import_x || !is_in_module_block(node.id(), ctx) {
            ctx.diagnostic(OxcDiagnostic::warn("Named exports are not allowed.").with_label(span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedExport>();
}
