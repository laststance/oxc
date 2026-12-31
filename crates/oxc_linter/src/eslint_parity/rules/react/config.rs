use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Config(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Is there for errors in the options of the React Compiler. The original never reports one: these
    /// errors belong to no place in a file, and the plugin leaves out such errors.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler cannot run with wrong options.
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
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Config, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Config>();
}
