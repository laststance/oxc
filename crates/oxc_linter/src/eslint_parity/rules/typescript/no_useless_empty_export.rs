use oxc_ast::ast::Statement;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext, eslint_parity::utils::typescript_b::is_definition_file, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUselessEmptyExport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `export {}` in a file that has other imports or exports.
    ///
    /// ### Why is this bad?
    ///
    /// `export {}` only turns a file into a module, which the others already did.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// export const value = 'Hello';
    /// export {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// export {};
    /// ```
    NoUselessEmptyExport,
    typescript,
    suspicious,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow empty exports that don't change anything in a module file.",
);

impl Rule for NoUselessEmptyExport {
    fn run_once(&self, ctx: &LintContext<'_>) {
        // The original also listens for namespaces, but their `body` is never a list
        let body = &ctx.nodes().program().body;
        let empty = |statement: &Statement| match statement {
            Statement::ExportNamedDeclaration(export) => export.specifiers.is_empty(),
            Statement::ExportFromDeclaration(export) => export.specifiers.is_empty(),
            _ => false,
        };
        if !body.iter().any(&empty) || is_definition_file(ctx) {
            return;
        }
        let has_other_export = body.iter().any(|statement| {
            !empty(statement)
                && matches!(
                    statement,
                    Statement::ExportAllDeclaration(_)
                        | Statement::ExportDefaultDeclaration(_)
                        | Statement::ExportDeclaration(_)
                        | Statement::ExportNamedDeclaration(_)
                        | Statement::ExportFromDeclaration(_)
                        | Statement::ImportDeclaration(_)
                        | Statement::TSExportAssignment(_)
                        | Statement::TSImportEqualsDeclaration(_)
                )
        });
        if !has_other_export {
            return;
        }
        for statement in body.iter().filter(|statement| empty(statement)) {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Empty export does nothing and can be removed.")
                    .with_label(statement.span()),
                |fixer| fixer.delete_range(statement.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUselessEmptyExport>();
}
