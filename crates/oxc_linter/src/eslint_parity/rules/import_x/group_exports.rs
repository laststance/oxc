use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::group_exports::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct GroupExports;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one `export { … }` for all named exports, or one `module.exports`.
    ///
    /// ### Why is this bad?
    ///
    /// A reader finds what a file offers in one place, and does not have to search all of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// export const b = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const a = 1;
    /// const b = 2;
    /// export { a, b };
    /// ```
    GroupExports,
    import_x,
    style,
    version = "1.100.0",
    short_description = "Require all named exports in one statement.",
);

impl Rule for GroupExports {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GroupExports>();
}
