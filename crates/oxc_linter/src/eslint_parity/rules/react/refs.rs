use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Refs(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports code that reads or sets `ref.current` while a component renders.
    ///
    /// ### Why is this bad?
    ///
    /// React does not render again when a ref changes, so the screen can show an old value.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const ref = useRef(0);
    ///   return <p>{ref.current}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const ref = useRef(0);
    ///   return <button onClick={() => (ref.current += 1)} />;
    /// }
    /// ```
    Refs,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow reading or writing refs during render.",
);

impl Rule for Refs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Refs, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Refs>();
}
