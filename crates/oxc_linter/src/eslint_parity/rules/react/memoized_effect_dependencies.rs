use oxc_macros::declare_oxc_lint;

use crate::{
    eslint_parity::utils::react_compiler_lint::CompilerOptions,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MemoizedEffectDependencies;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Does nothing. The original lists it for the category `EffectDependencies` of the React Compiler, and
    /// no code of the compiler reports an error of that category.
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
    /// function App({ a }) {
    ///   useEffect(() => log(a), [a]);
    /// }
    /// ```
    MemoizedEffectDependencies,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate that effect dependencies are memoized.",
);

impl Rule for MemoizedEffectDependencies {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value).map(|_| Self)
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MemoizedEffectDependencies>();
}
