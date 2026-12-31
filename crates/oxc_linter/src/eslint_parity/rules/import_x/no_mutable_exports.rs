use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_mutable_exports::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMutableExports;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an export of a variable that is declared with `let` or `var`.
    ///
    /// ### Why is this bad?
    ///
    /// The value can change while other files use it, and nothing in those files shows that.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export let count = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export const count = 1;
    /// ```
    NoMutableExports,
    import_x,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow exports of variables that can change.",
);

impl Rule for NoMutableExports {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMutableExports>();
}
