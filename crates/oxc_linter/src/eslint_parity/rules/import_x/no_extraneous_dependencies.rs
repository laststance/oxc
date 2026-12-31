use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_extraneous_dependencies::{Config, ExtraneousDependenciesRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoExtraneousDependencies(Box<ExtraneousDependenciesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import of a package that `package.json` does not list.
    ///
    /// ### Why is this bad?
    ///
    /// Such a package is only there because another one needs it. It can vanish or change its version
    /// with the next install.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, if `package.json` does not list `lodash`:
    /// ```js
    /// import _ from "lodash";
    /// ```
    ///
    /// Examples of **correct** code for this rule, if `package.json` lists `react`:
    /// ```js
    /// import React from "react";
    /// ```
    NoExtraneousDependencies,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports of packages that `package.json` does not list.",
);

impl Rule for NoExtraneousDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ExtraneousDependenciesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraneousDependencies>();
}
