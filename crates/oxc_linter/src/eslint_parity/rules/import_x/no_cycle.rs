use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_cycle::{Config, CycleRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCycle(Box<CycleRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import that leads back to the file itself over other files.
    ///
    /// ### Why is this bad?
    ///
    /// Two files that import each other cannot both run first. One of them sees `undefined` where it
    /// expects a value, and which one depends on where the program starts.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // b.js: import "./a";
    /// // a.js:
    /// import { b } from "./b";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // b.js: export const b = 1;
    /// // a.js:
    /// import { b } from "./b";
    /// ```
    NoCycle,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow files that import each other.",
);

impl Rule for NoCycle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        CycleRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCycle>();
}
