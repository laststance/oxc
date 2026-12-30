use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_relative_parent_imports::{Config, ParentImportsRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRelativeParentImports(Box<ParentImportsRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import that leads to a folder above the file.
    ///
    /// ### Why is this bad?
    ///
    /// In a project where folders only depend on what is inside of them, each folder can move or
    /// become a package of its own.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "../a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "./folder/a";
    /// ```
    NoRelativeParentImports,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports from folders above the file.",
);

impl Rule for NoRelativeParentImports {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        ParentImportsRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRelativeParentImports>();
}
