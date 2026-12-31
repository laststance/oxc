use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MemoDependencies(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Compares the dependencies of `useMemo` and `useCallback` with the values that the callback reads.
    ///
    /// ### Why is this bad?
    ///
    /// A missing dependency keeps an old value on the screen. An extra one throws the kept value away too
    /// often.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ a, b }) {
    ///   const sum = useMemo(() => a + b, [a]);
    ///   return <p>{sum}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ a, b }) {
    ///   const sum = useMemo(() => a + b, [a, b]);
    ///   return <p>{sum}</p>;
    /// }
    /// ```
    MemoDependencies,
    react,
    correctness,
    suggestion,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate the dependencies of `useMemo` and `useCallback`.",
);

impl Rule for MemoDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::MemoDependencies, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MemoDependencies>();
}
