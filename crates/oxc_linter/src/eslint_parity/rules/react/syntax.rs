use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Syntax(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports code that is not valid JavaScript, such as a new value for a `const` variable.
    ///
    /// ### Why is this bad?
    ///
    /// The code throws an error when it runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const x = 0;
    ///   x = 1;
    ///   return <p>{x}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   let x = 0;
    ///   x = 1;
    ///   return <p>{x}</p>;
    /// }
    /// ```
    Syntax,
    react,
    correctness,
    suggestion,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate against invalid syntax.",
);

impl Rule for Syntax {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Syntax, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Syntax>();
}
