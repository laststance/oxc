use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_anonymous_default_export::AnonymousExportRule, utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAnonymousDefaultExport(AnonymousExportRule);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default export without a name.
    ///
    /// ### Why is this bad?
    ///
    /// The name helps to find the thing in the project, and shows up in error messages.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default function () {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default function run() {}
    /// ```
    NoAnonymousDefaultExport,
    import_x,
    restriction,
    config = AnonymousExportRule,
    version = "1.100.0",
    short_description = "Require a name for a default export.",
);

impl Rule for NoAnonymousDefaultExport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        AnonymousExportRule::new(value).map(Self)
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAnonymousDefaultExport>();
}
