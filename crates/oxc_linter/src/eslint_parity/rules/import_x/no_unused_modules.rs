use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_unused_modules::UnusedModulesRule, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedModules(Box<UnusedModulesRule>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports exports that no other file uses, and files without exports.
    ///
    /// The rule does nothing until the options turn on `unusedExports` or `missingExports`.
    ///
    /// ### Why is this bad?
    ///
    /// An export without a use is code that nobody needs any more, or a mistake in another file.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "unusedExports": true }`:
    /// ```js
    /// // No other file imports this
    /// export const a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "missingExports": true }`:
    /// ```js
    /// export const a = 1;
    /// ```
    NoUnusedModules,
    import_x,
    restriction,
    config = UnusedModulesRule,
    version = "1.100.0",
    short_description = "Disallow exports that no other file uses.",
);

impl Rule for NoUnusedModules {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        UnusedModulesRule::new(value).map(|rule| Self(Box::new(rule)))
    }

    fn run_once(&self, ctx: &LintContext) {
        self.0.run(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedModules>();
}
