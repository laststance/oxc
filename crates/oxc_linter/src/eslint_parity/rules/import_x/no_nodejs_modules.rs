use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_nodejs_modules::NodejsModulesRule, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNodejsModules(Box<NodejsModulesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports imports of modules that are a part of Node.js, such as `fs`.
    ///
    /// ### Why is this bad?
    ///
    /// Browsers do not have these modules, so code for a website cannot use them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import fs from "fs";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoNodejsModules,
    import_x,
    restriction,
    config = NodejsModulesRule,
    version = "1.100.0",
    short_description = "Disallow imports of modules that are a part of Node.js.",
);

impl Rule for NoNodejsModules {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        NodejsModulesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNodejsModules>();
}
