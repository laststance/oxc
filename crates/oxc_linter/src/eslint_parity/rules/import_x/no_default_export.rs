use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_default_export::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDefaultExport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports default exports.
    ///
    /// ### Why is this bad?
    ///
    /// Every file can import a default export under another name. A named export keeps its name, so
    /// editors and searches find all uses.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// export default function a() {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// export function a() {}
    /// ```
    NoDefaultExport,
    import_x,
    restriction,
    tokens,
    version = "1.100.0",
    short_description = "Disallow default exports.",
);

impl Rule for NoDefaultExport {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDefaultExport>();
}
