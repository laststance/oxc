use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_unresolved::{Config, UnresolvedRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnresolved(Box<UnresolvedRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import whose path leads to no file or package.
    ///
    /// ### Why is this bad?
    ///
    /// The code fails when it loads the module.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { value } from "./file-that-does-not-exist";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { value } from "./file-that-exists";
    /// ```
    NoUnresolved,
    import_x,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Ensure imports lead to a module that exists.",
);

impl Rule for NoUnresolved {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UnresolvedRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnresolved>();
}
