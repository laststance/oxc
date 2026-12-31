use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Purity(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports calls of functions such as `Math.random` and `Date.now` while a component renders.
    ///
    /// ### Why is this bad?
    ///
    /// The result differs in every render, so the screen changes for no reason.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const id = Math.random();
    ///   return <p id={id} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const id = useId();
    ///   return <p id={id} />;
    /// }
    /// ```
    Purity,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow calling known impure functions during render.",
);

impl Rule for Purity {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Purity, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Purity>();
}
