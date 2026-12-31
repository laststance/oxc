use oxc_macros::declare_oxc_lint;

use crate::rule::Rule;

#[derive(Debug, Default, Clone)]
pub struct ComponentHookFactories;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Does nothing. The original keeps the name of a rule that it removed in 7.1.0.
    ///
    /// ### Why is this bad?
    ///
    /// The rule only exists so that a config with its name still works.
    ///
    /// ### Examples
    ///
    /// The rule has no **incorrect** code.
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   return <div />;
    /// }
    /// ```
    ComponentHookFactories,
    react,
    correctness,
    version = "1.100.0",
    short_description = "Deprecated: this rule has been removed in 7.1.0.",
);

impl Rule for ComponentHookFactories {}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ComponentHookFactories>();
}
