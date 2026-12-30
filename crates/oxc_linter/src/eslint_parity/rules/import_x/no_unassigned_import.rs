use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_unassigned_import::UnassignedImportRule, utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnassignedImport(Box<UnassignedImportRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `import "a"`, and `require("a")` on its own.
    ///
    /// ### Why is this bad?
    ///
    /// Such an import only runs the module for what it changes elsewhere. A reader cannot see what
    /// that is.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoUnassignedImport,
    import_x,
    suspicious,
    config = UnassignedImportRule,
    version = "1.100.0",
    short_description = "Disallow imports that take nothing from the module.",
);

impl Rule for NoUnassignedImport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UnassignedImportRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnassignedImport>();
}
