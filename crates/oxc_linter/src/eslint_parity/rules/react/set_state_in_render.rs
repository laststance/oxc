use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct SetStateInRender(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports code that sets state in every render.
    ///
    /// ### Why is this bad?
    ///
    /// Setting state renders the component again, which sets the state again.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const [a, setA] = useState(0);
    ///   setA(1);
    ///   return <p>{a}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const [a, setA] = useState(1);
    ///   return <p>{a}</p>;
    /// }
    /// ```
    SetStateInRender,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow setting state during render.",
);

impl Rule for SetStateInRender {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::RenderSetState, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SetStateInRender>();
}
