use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_internal_modules::{Config, InternalModulesRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoInternalModules(Box<InternalModulesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import of a file inside a folder or package, such as `./actions/get-user`.
    ///
    /// ### Why is this bad?
    ///
    /// A folder with an index file says there what it offers. Code that imports the other files
    /// breaks when they move.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { getUser } from "./actions/get-user";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { getUser } from "./actions";
    /// ```
    NoInternalModules,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports of files inside other modules.",
);

impl Rule for NoInternalModules {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        InternalModulesRule::new(value, Original::ImportX).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInternalModules>();
}
