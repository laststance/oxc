use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct AvoidReExportAll;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `export * from`.
    ///
    /// ### Why is this bad?
    ///
    /// Whoever imports one name of such a file loads all of the others too. A bundler can often not
    /// tell which of them are unused.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export * from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export { value } from "./a";
    /// ```
    AvoidReExportAll,
    import_x,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `export * from`.",
);

impl Rule for AvoidReExportAll {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ExportAllDeclaration(export) = node.kind() else { return };
        // `declare module "a" { export * from "b" }` only has types
        let is_in_module = matches!(ctx.nodes().parent_kind(node.id()), AstKind::TSModuleBlock(_));
        if !export.export_kind.is_type() && !is_in_module {
            ctx.diagnostic(
                OxcDiagnostic::warn("Avoid re-exporting * from a module, it leads to unused imports and prevents treeshaking.")
                    .with_label(export.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AvoidReExportAll>();
}
