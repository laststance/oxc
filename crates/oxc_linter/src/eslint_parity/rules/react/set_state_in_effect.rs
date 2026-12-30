use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct SetStateInEffect(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports effects that set state right away, not in a callback.
    ///
    /// ### Why is this bad?
    ///
    /// The component renders once with the old state, and again after the effect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App({ a }) {
    ///   const [b, setB] = useState(0);
    ///   useEffect(() => {
    ///     setB(a);
    ///   }, [a]);
    ///   return <p>{b}</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App({ a }) {
    ///   const b = a;
    ///   return <p>{b}</p>;
    /// }
    /// ```
    SetStateInEffect,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow calling `setState` synchronously in an effect.",
);

impl Rule for SetStateInEffect {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::EffectSetState, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SetStateInEffect>();
}
