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
pub struct NoWebpackLoaderSyntax;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import with `!` in its path, which tells webpack how to load the file.
    ///
    /// ### Why is this bad?
    ///
    /// Only webpack understands it, so no other tool can run or check the file. The webpack config is the
    /// place for it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import styles from "style-loader!css-loader!./styles.css";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import styles from "./styles.css";
    /// ```
    NoWebpackLoaderSyntax,
    import,
    restriction,
    version = "1.100.0",
    short_description = "Disallow webpack loaders in import paths.",
);

impl Rule for NoWebpackLoaderSyntax {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/no_webpack_loader_syntax.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let imports = ImportContext::new(ctx, original);
    let options = ModuleOptions { commonjs: true, ..ModuleOptions::default() };
    let Ok(filter) = RequestFilter::new(&options) else { return };
    for request in imports.requests() {
        let name = request.specifier;
        if name.contains('!') && filter.includes(request, original) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Unexpected '!' in '{name}'. Do not use import syntax to configure webpack loaders."
                ))
                .with_label(request.importer),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWebpackLoaderSyntax>();
}
