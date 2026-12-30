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
    /// Disallows a function in a loop that reads a variable which the loop may change.
    ///
    /// ### Why is this bad?
    ///
    /// The function sees the value of the variable when it runs, not when the loop made it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (var i = 0; i < 10; i++) {
    ///   funcs[i] = function () {
    ///     return i;
    ///   };
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (let i = 0; i < 10; i++) {
    ///   funcs[i] = function () {
    ///     return i;
    ///   };
    /// }
    /// ```
    NoLoopFunc,
    typescript,
    pedantic,
    version = "1.100.0",
    short_description =
        "Disallow function declarations that contain unsafe references inside loop statements.",
);

impl Rule for NoLoopFunc {
    fn run_once(&self, ctx: &LintContext<'_>) {
        check_loop_functions(
            LoopFunctionOptions { allows_type_references: true, names_once: false },
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLoopFunc>();
}
