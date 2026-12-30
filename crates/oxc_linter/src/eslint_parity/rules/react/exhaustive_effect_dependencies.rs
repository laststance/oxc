use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ExhaustiveEffectDependencies(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Compares the dependencies of effects with the values that the effect reads. The compiler only does
    /// so with the option `environment.validateExhaustiveEffectDependencies`.
    ///
    /// ### Why is this bad?
    ///
    /// A missing dependency leaves an effect with old values. An extra one runs it too often.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// // { "environment": { "validateExhaustiveEffectDependencies": "all" } }
    /// function App({ a, b }) {
    ///   useEffect(() => {
    ///     log(a, b);
    ///   }, [a]);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// // { "environment": { "validateExhaustiveEffectDependencies": "all" } }
    /// function App({ a, b }) {
    ///   useEffect(() => {
    ///     log(a, b);
    ///   }, [a, b]);
    /// }
    /// ```
    ExhaustiveEffectDependencies,
    react,
    correctness,
    suggestion,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate that effect dependencies are exhaustive.",
);

impl Rule for ExhaustiveEffectDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::EffectExhaustiveDependencies, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ExhaustiveEffectDependencies>();
}
