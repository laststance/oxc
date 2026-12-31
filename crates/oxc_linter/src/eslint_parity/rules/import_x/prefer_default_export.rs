use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::prefer_default_export::DefaultExportRule, utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct PreferDefaultExport(DefaultExportRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a file with only one export to make it the default export.
    ///
    /// ### Why is this bad?
    ///
    /// A project can agree that a file with one purpose has a default export. A reader then knows
    /// from the import what kind of file it is.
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
    PreferDefaultExport,
    import_x,
    style,
    config = DefaultExportRule,
    version = "1.100.0",
    short_description = "Require a default export in a file with a single export.",
);

impl Rule for PreferDefaultExport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultExportRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferDefaultExport>();
}
