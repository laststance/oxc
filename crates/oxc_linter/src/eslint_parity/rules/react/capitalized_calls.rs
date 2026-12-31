use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct CapitalizedCalls(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports calls of functions whose name starts with an uppercase letter.
    ///
    /// ### Why is this bad?
    ///
    /// Such a function mostly is a component. If the code calls it, React does not know about it, and its
    /// Hooks become Hooks of the caller.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   return <div>{Child()}</div>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   return <div><Child /></div>;
    /// }
    /// ```
    CapitalizedCalls,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow calling capitalized functions instead of using JSX.",
);

impl Rule for CapitalizedCalls {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::CapitalizedCalls, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CapitalizedCalls>();
}
