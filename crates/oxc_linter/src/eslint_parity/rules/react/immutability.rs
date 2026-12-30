use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Immutability(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports code that changes props, state, context or other values that belong to React.
    ///
    /// ### Why is this bad?
    ///
    /// React compares values by identity. It does not see a change inside of an object, so the screen keeps
    /// the old data.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   items.sorted = true;
    ///   return <p>{items.length}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function List({ items }) {
    ///   const all = [...items, 1];
    ///   return <p>{all.length}</p>;
    /// }
    /// ```
    Immutability,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow mutating props, state and other immutable values.",
);

impl Rule for Immutability {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Immutability, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Immutability>();
}
