use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_restricted_paths::{Config, RestrictedPathsRule},
        utils::import::Original,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoRestrictedPaths(Box<RestrictedPathsRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import from a folder that the config closes for the importing file.
    ///
    /// ### Why is this bad?
    ///
    /// Some parts of a project must not depend on others. A browser file that imports server code
    /// fails, or puts that code in the bundle.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule in `client/index.js`, with a zone from `./server`
    /// to `./client`:
    /// ```js
    /// import db from "../server/db";
    /// ```
    ///
    /// Examples of **correct** code for this rule in the same file:
    /// ```js
    /// import api from "./api";
    /// ```
    NoRestrictedPaths,
    import_x,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow imports between folders.",
);

impl Rule for NoRestrictedPaths {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        RestrictedPathsRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRestrictedPaths>();
}
