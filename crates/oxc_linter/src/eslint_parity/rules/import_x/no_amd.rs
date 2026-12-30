use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::{rules::import::no_amd::check, utils::import::Original},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAmd;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `require([…], …)` and `define([…], …)` at the top of a file.
    ///
    /// ### Why is this bad?
    ///
    /// AMD is an old format for modules. `import` works everywhere without a library.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// define(["a"], function (a) {});
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// import a from "a";
    /// ```
    NoAmd,
    import_x,
    restriction,
    version = "1.100.0",
    short_description = "Disallow AMD `require` and `define`.",
);

impl Rule for NoAmd {
    fn run_once(&self, ctx: &LintContext) {
        check(ctx, Original::ImportX);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAmd>();
}
