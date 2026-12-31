use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Todo(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports syntax that the React Compiler does not know yet.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler skips a component with such syntax.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   var count = 0;
    ///   return <p>{count}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Counter() {
    ///   const count = 0;
    ///   return <p>{count}</p>;
    /// }
    /// ```
    Todo,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Report features that the React Compiler has not implemented.",
);

impl Rule for Todo {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Todo, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Todo>();
}
