use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react_dom_web_api::{TimerRule, check_timers},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct WebApiNoLeakedTimeout;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that a `setTimeout` in an effect is cleared with `clearTimeout`.
    ///
    /// ### Why is this bad?
    ///
    /// A timer that outlives its component runs code on state that is gone.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   setTimeout(tick, 1000);
    /// }, []);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   const id = setTimeout(tick, 1000);
    ///   return () => clearTimeout(id);
    /// }, []);
    /// ```
    WebApiNoLeakedTimeout,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Require `setTimeout` to be cleared.",
);

impl Rule for WebApiNoLeakedTimeout {
    fn run_once(&self, ctx: &LintContext) {
        check_timers(
            ctx,
            &TimerRule {
                set: "setTimeout",
                clear: "clearTimeout",
                expected_id: "A 'setTimeout' must be assigned to a variable for proper cleanup.",
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WebApiNoLeakedTimeout>();
}
