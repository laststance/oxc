use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_named_as_default::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedAsDefault;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a default import that has the name of another export of the same module.
    ///
    /// ### Why is this bad?
    ///
    /// The braces are easy to forget. The import then holds the default export, and the name says
    /// that it is something else.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js: export default 1; export const value = 2;
    /// import value from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js: export default 1; export const value = 2;
    /// import a, { value } from "./a";
    /// ```
    NoNamedAsDefault,
    import_x,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow a default import under the name of another export.",
);

impl Rule for NoNamedAsDefault {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedAsDefault>();
}
