use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::newline_after_import::NewlineRule, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NewlineAfterImport(Box<NewlineRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an empty line after the last import at the top of a file.
    ///
    /// ### Why is this bad?
    ///
    /// Without the line, a reader can miss where the imports end.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "a";
    /// a();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    ///
    /// a();
    /// ```
    NewlineAfterImport,
    import_x,
    style,
    tokens,
    fix,
    config = NewlineRule,
    version = "1.100.0",
    short_description = "Require an empty line after the last import.",
);

impl Rule for NewlineAfterImport {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NewlineRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewlineAfterImport>();
}
