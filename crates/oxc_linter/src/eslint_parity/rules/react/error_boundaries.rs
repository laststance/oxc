use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ErrorBoundaries(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports JSX inside of a `try` block.
    ///
    /// ### Why is this bad?
    ///
    /// JSX only describes a component. React renders it later, outside of the `try` block, so the `catch`
    /// never sees its errors.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   try {
    ///     return <Child />;
    ///   } catch {
    ///     return null;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   return <ErrorBoundary><Child /></ErrorBoundary>;
    /// }
    /// ```
    ErrorBoundaries,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow JSX in `try` blocks in place of error boundaries.",
);

impl Rule for ErrorBoundaries {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::ErrorBoundaries, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ErrorBoundaries>();
}
