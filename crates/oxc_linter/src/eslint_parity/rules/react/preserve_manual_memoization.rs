use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct PreserveManualMemoization(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `useMemo` and `useCallback` that the React Compiler cannot keep as they are.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler skips the whole component then. Mostly the dependencies do not name what the callback
    /// reads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ user }) {
    ///   const name = useMemo(() => user.name.trim(), [user?.name]);
    ///   return <p>{name}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ user }) {
    ///   const name = useMemo(() => user.name.trim(), [user.name]);
    ///   return <p>{name}</p>;
    /// }
    /// ```
    PreserveManualMemoization,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate that the compiler preserves existing manual memoization.",
);

impl Rule for PreserveManualMemoization {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::PreserveManualMemo, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreserveManualMemoization>();
}
