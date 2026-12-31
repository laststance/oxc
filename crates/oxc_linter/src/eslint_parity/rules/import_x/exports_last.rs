use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::exports_last::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ExportsLast;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires all exports to stand at the end of a file.
    ///
    /// ### Why is this bad?
    ///
    /// A reader who wants to know what a file offers has to search all of it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// const b = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const b = 2;
    /// export const a = 1;
    /// ```
    ExportsLast,
    import_x,
    style,
    version = "1.100.0",
    short_description = "Require exports at the end of a file.",
);

impl Rule for ExportsLast {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExportsLast>();
}
