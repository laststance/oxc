use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        import::{Original, program_span},
        import_export_map::is_module,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Unambiguous;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a file without any `import` or `export`.
    ///
    /// ### Why is this bad?
    ///
    /// A tool can then only guess whether the file is a module or an old script. The same code can
    /// behave differently in the two.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// run();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// run();
    /// export {};
    /// ```
    Unambiguous,
    import,
    restriction,
    version = "1.100.0",
    short_description = "Require an `import` or `export` in every file.",
);

impl Rule for Unambiguous {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::Import);
    }
}

/// The body of the rule. `rules/import_x/unambiguous.rs` runs it too.
pub fn check(ctx: &LintContext, original: Original) {
    let program = ctx.nodes().program();
    if estree_nodes::is_module(ctx) && !is_module(program) {
        ctx.diagnostic(
            OxcDiagnostic::warn("This module could be parsed as a valid script.")
                .with_label(program_span(ctx, original)),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Unambiguous>();
}
