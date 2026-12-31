use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_self_import::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSelfImport;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a file that imports itself.
    ///
    /// ### Why is this bad?
    ///
    /// Such an import does nothing useful. It is most often left over after code moved to another file.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// // a.js
    /// import { b } from "./a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // a.js
    /// import { b } from "./b";
    /// ```
    NoSelfImport,
    import_x,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow a file from importing itself.",
);

impl Rule for NoSelfImport {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSelfImport>();
}
