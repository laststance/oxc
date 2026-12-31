use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct UseMemo(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports calls of `useMemo` that the React Compiler cannot read, such as a callback with a
    /// parameter.
    ///
    /// ### Why is this bad?
    ///
    /// React calls the callback without arguments, and expects one value from it. Other callbacks do not
    /// do what they look like.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ a }) {
    ///   const value = useMemo((x) => a + x, [a]);
    ///   return value;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ a }) {
    ///   const value = useMemo(() => a + 1, [a]);
    ///   return value;
    /// }
    /// ```
    UseMemo,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate usage of the `useMemo` Hook against common mistakes.",
);

impl Rule for UseMemo {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::UseMemo, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UseMemo>();
}
