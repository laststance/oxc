use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::max_dependencies::{Config, DependenciesRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct MaxDependencies(Box<DependenciesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how many modules a file imports.
    ///
    /// ### Why is this bad?
    ///
    /// A file with many imports often does several things at once, and is hard to test.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// import a from "a";
    /// import b from "b";
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// import a from "a";
    /// ```
    MaxDependencies,
    import_x,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Limit the number of modules that a file imports.",
);

impl Rule for MaxDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DependenciesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxDependencies>();
}
