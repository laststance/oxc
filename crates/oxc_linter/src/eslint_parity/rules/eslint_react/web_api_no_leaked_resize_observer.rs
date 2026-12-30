use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react_dom_web_api::{ObserverRule, check_observers},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct WebApiNoLeakedResizeObserver;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that a `ResizeObserver` from a component or hook gets disconnected.
    ///
    /// ### Why is this bad?
    ///
    /// An observer that stays connected keeps its callback and its elements in memory.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   const observer = new ResizeObserver(update);
    ///   observer.observe(element);
    /// }, []);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   const observer = new ResizeObserver(update);
    ///   observer.observe(element);
    ///   return () => observer.disconnect();
    /// }, []);
    /// ```
    WebApiNoLeakedResizeObserver,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Require `ResizeObserver` to be disconnected.",
);

impl Rule for WebApiNoLeakedResizeObserver {
    fn run_once(&self, ctx: &LintContext) {
        check_observers(
            ctx,
            &ObserverRule {
                class: "ResizeObserver",
                floating: "A 'ResizeObserver' instance created in component or custom hook must be assigned to a variable for proper cleanup.",
                control_flow: "Dynamically added 'ResizeObserver.observe' should be cleared all at once using 'ResizeObserver.disconnect' in the cleanup function.",
                cleanup: "A 'ResizeObserver' instance created in 'useEffect' must be disconnected in the cleanup function.",
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WebApiNoLeakedResizeObserver>();
}
