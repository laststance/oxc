use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::typescript_extends_b::{LoopFunctionOptions, check_loop_functions},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoLoopFunc;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a function in a loop that reads a variable which the loop changes.
    ///
    /// ### Why is this bad?
    ///
    /// The function sees the variable and not the value it had in that round. If it runs later, all
    /// rounds give the last value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (var i = 0; i < 3; i++) {
    ///   buttons[i].onclick = () => open(i);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (let i = 0; i < 3; i++) {
    ///   buttons[i].onclick = () => open(i);
    /// }
    /// ```
    NoLoopFunc,
    eslint,
    pedantic,
    version = "1.100.0",
    short_description =
        "Disallow function declarations that contain unsafe references inside loop statements.",
);

impl Rule for NoLoopFunc {
    fn run_once(&self, ctx: &LintContext) {
        check_loop_functions(
            LoopFunctionOptions { allows_type_references: false, names_once: true },
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLoopFunc>();
}
