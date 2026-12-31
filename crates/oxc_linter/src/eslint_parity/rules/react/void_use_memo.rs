use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct VoidUseMemo(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports `useMemo` without a result, or with a result that nobody reads.
    ///
    /// ### Why is this bad?
    ///
    /// `useMemo` keeps a value. Code that only has side effects belongs in an effect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ items }) {
    ///   useMemo(() => {
    ///     items.sort();
    ///   }, [items]);
    ///   return <List items={items} />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ items }) {
    ///   const sorted = useMemo(() => [...items].sort(), [items]);
    ///   return <List items={sorted} />;
    /// }
    /// ```
    VoidUseMemo,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate that `useMemo` returns a value and that the component uses it.",
);

impl Rule for VoidUseMemo {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::VoidUseMemo, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<VoidUseMemo>();
}
