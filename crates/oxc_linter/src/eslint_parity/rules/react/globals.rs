use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Globals(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports components and Hooks that set a variable of the module or a global while they render.
    ///
    /// ### Why is this bad?
    ///
    /// React can render a component many times, or stop halfway. Each time changes the variable again.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// let count = 0;
    /// function App() {
    ///   count = count + 1;
    ///   return <p>{count}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App() {
    ///   const [count, setCount] = useState(0);
    ///   return <button onClick={() => setCount(count + 1)}>{count}</button>;
    /// }
    /// ```
    Globals,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow assignment to globals during render.",
);

impl Rule for Globals {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Globals, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Globals>();
}
