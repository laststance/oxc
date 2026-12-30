use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_react_dom_web_api::{ObserverRule, check_observers},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct WebApiNoLeakedIntersectionObserver;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires that a `IntersectionObserver` from a component or hook gets disconnected.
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
    ///   const observer = new IntersectionObserver(update);
    ///   observer.observe(element);
    /// }, []);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// useEffect(() => {
    ///   const observer = new IntersectionObserver(update);
    ///   observer.observe(element);
    ///   return () => observer.disconnect();
    /// }, []);
    /// ```
    WebApiNoLeakedIntersectionObserver,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Require `IntersectionObserver` to be disconnected.",
);

impl Rule for WebApiNoLeakedIntersectionObserver {
    fn run_once(&self, ctx: &LintContext) {
        check_observers(
            ctx,
            &ObserverRule {
                class: "IntersectionObserver",
                floating: "An 'IntersectionObserver' instance created in component or custom hook must be assigned to a variable for proper cleanup.",
                control_flow: "Dynamically added 'IntersectionObserver.observe' should be cleared all at once using 'IntersectionObserver.disconnect' in the cleanup function.",
                cleanup: "An 'IntersectionObserver' instance created in 'useEffect' must be disconnected in the cleanup function.",
            },
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<WebApiNoLeakedIntersectionObserver>();
}
