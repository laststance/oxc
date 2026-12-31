use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        import::Original,
        import_file::ImportContext,
        import_requests::{ModuleOptions, RequestFilter},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSelfImport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a file that imports itself.
    ///
    /// ### Why is this bad?
    ///
    /// Such an import does nothing useful. It is most often left over after code moved to another file.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js
    /// import { b } from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js
    /// import { b } from "./b";
    /// ```
    NoSelfImport,
    import,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow a file from importing itself.",
);

impl Rule for NoSelfImport {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_self_import.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let imports = ImportContext::new(ctx, original);
    let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
    let Ok(filter) = RequestFilter::new(&options) else { return };
    for request in imports.requests() {
        if filter.includes(request, original)
            && imports.resolve(request.specifier).path() == Some(imports.path())
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Module imports itself.").with_label(request.importer),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSelfImport>();
}
