use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{
        rules::import::no_absolute_path::AbsolutePathRule,
        utils::{import::Original, import_requests::ModuleOptions},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAbsolutePath(Box<AbsolutePathRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an import with an absolute path, such as `/a/b.js`.
    ///
    /// ### Why is this bad?
    ///
    /// The path only exists on one computer.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// import a from "/home/me/project/a.js";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "./a.js";
    /// ```
    NoAbsolutePath,
    import_x,
    suspicious,
    fix,
    config = ModuleOptions,
    version = "1.100.0",
    short_description = "Disallow imports with an absolute path.",
);

impl Rule for NoAbsolutePath {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        AbsolutePathRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAbsolutePath>();
}
