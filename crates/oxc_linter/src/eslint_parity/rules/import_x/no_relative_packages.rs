use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_relative_packages::RelativePackagesRule,
        utils::{import::Original, import_requests::ModuleOptions},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRelativePackages(Box<RelativePackagesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a relative import that leads to a file of another package.
    ///
    /// ### Why is this bad?
    ///
    /// Such an import only works inside the monorepo. It breaks once a package is published, and it
    /// goes around what the other package exports.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import { value } from "../other-package";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import { value } from "other-package";
    /// ```
    NoRelativePackages,
    import_x,
    suspicious,
    fix,
    config = ModuleOptions,
    version = "1.100.0",
    short_description = "Disallow imports of other packages through relative paths.",
);

impl Rule for NoRelativePackages {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        RelativePackagesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRelativePackages>();
}
