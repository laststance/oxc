use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::export::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Export;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports two exports of one name, and `export *` from a module without named exports.
    ///
    /// ### Why is this bad?
    ///
    /// Two exports of one name are an error in JavaScript. With `export *`, the name silently goes
    /// missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export { b as a } from "b";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export { b } from "b";
    /// ```
    Export,
    import_x,
    correctness,
    version = "1.100.0",
    short_description = "Disallow two exports of one name.",
);

impl Rule for Export {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Export>();
}
