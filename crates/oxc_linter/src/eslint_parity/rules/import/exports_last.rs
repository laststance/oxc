use oxc_ast::ast::Statement;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::{import::Original, import_statements::is_export},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ExportsLast;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires all exports to stand at the end of a file.
    ///
    /// ### Why is this bad?
    ///
    /// A reader who wants to know what a file offers has to search all of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// const b = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const b = 2;
    /// export const a = 1;
    /// ```
    ExportsLast,
    import,
    style,
    version = "1.100.0",
    short_description = "Require exports at the end of a file.",
);

impl Rule for ExportsLast {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/exports_last.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let is_export = |statement: &Statement| {
        is_export(statement)
            || (original == Original::ImportX
                && matches!(
                    statement,
                    Statement::TSExportAssignment(_) | Statement::TSNamespaceExportDeclaration(_)
                ))
    };
    let body = &ctx.nodes().program().body;
    let last = body.iter().rposition(|statement| !is_export(statement)).unwrap_or(0);
    for statement in body[..last].iter().filter(|statement| is_export(statement)) {
        ctx.diagnostic(
            OxcDiagnostic::warn("Export statements should appear at the end of the file")
                .with_label(statement.span()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExportsLast>();
}
