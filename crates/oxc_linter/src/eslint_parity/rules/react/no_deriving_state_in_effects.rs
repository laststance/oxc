use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoDerivingStateInEffects(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports effects that compute state from props and other state.
    ///
    /// ### Why is this bad?
    ///
    /// The component can compute the value while it renders. An effect does it one render late.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Form() {
    ///   const [first, setFirst] = useState("A");
    ///   const [name, setName] = useState("");
    ///   useEffect(() => {
    ///     setName(first + "!");
    ///   }, [first]);
    ///   return <p>{name}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Form() {
    ///   const [first, setFirst] = useState("A");
    ///   return <p>{first + "!"}</p>;
    /// }
    /// ```
    NoDerivingStateInEffects,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow deriving values from state in an effect.",
);

impl Rule for NoDerivingStateInEffects {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::EffectDerivationsOfState, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDerivingStateInEffects>();
}
