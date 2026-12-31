use oxc_macros::declare_oxc_lint;

use crate::{
    eslint_parity::utils::react_compiler_lint::CompilerOptions,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Config;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Does nothing. The original reports wrong types from the compiler option `moduleTypeProvider`. That
    /// option is a function, which no JSON config can hold.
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
    Config,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate the compiler configuration options.",
);

impl Rule for Config {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value).map(|_| Self)
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Config>();
}
