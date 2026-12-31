use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_named_export::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNamedExport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports named exports.
    ///
    /// ### Why is this bad?
    ///
    /// A project can decide that each file has one purpose and one default export. A named export
    /// breaks that agreement.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export const a = 1;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export default 1;
    /// ```
    NoNamedExport,
    import_x,
    restriction,
    version = "1.100.0",
    short_description = "Disallow named exports.",
);

impl Rule for NoNamedExport {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNamedExport>();
}
