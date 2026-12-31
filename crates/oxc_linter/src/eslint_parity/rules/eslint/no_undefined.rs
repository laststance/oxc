use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoUndefined;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the name `undefined`.
    ///
    /// ### Why is this bad?
    ///
    /// `undefined` is a variable and not a keyword, so inner code can declare another value for it.
    /// A variable that nothing assigned already is `undefined`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const value = undefined;
    /// if (value === undefined) {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let value;
    /// if (typeof value === "undefined") {
    /// }
    /// ```
    NoUndefined,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow the use of `undefined` as an identifier.",
);

impl Rule for NoUndefined {
    fn run_once(&self, ctx: &LintContext) {
        // An escape can hide the name, all other files need no scopes
        let source = ctx.source_text();
        if !source.contains("undefined") && !source.contains("\\u") {
            return;
        }
        let report = |span: Span| {
            ctx.diagnostic(OxcDiagnostic::warn("Unexpected use of undefined.").with_label(span));
        };
        let scopes = ctx.scope_manager();
        for variable in scopes.variables.iter().filter(|variable| variable.name == "undefined") {
            // The first value of a declaration is the same place as the definition below
            for reference in &variable.references {
                let reference = &scopes.references[*reference];
                if !reference.is_init {
                    report(reference.identifier.span);
                }
            }
            for definition in &variable.defs {
                report(definition.name);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUndefined>();
}
