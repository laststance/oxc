use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Invariant(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports places where the React Compiler finds a mistake in its own work.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler skips the component. The code can be fine, so this only helps to report a bug.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Steps({ count }) {
    ///   let step = 0;
    ///   for (; step < count; step++) {
    ///     log(step);
    ///   }
    ///   return <p>{step}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Steps({ count }) {
    ///   for (let step = 0; step < count; step++) {
    ///     log(step);
    ///   }
    ///   return <p>{count}</p>;
    /// }
    /// ```
    Invariant,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Report internal invariants of the React Compiler.",
);

impl Rule for Invariant {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Invariant, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Invariant>();
}
