use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct RuleSuppression(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports comments that turn off the rules of Hooks in a component. The compiler finds these
    /// mistakes by itself with its default options, so this only reports if an option turns that off.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler only works with code that follows these rules, so it skips the component.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// // { "environment": { "validateHooksUsage": false } }
    /// function App({ isOpen }) {
    ///   if (isOpen) {
    ///     // eslint-disable-next-line react-hooks/rules-of-hooks
    ///     useEffect(() => {});
    ///   }
    ///   return <p>Hello</p>;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// // { "environment": { "validateHooksUsage": false } }
    /// function App({ isOpen }) {
    ///   useEffect(() => {
    ///     if (isOpen) {}
    ///   });
    ///   return <p>Hello</p>;
    /// }
    /// ```
    RuleSuppression,
    react,
    correctness,
    suggestion,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate against suppression of other rules.",
);

impl Rule for RuleSuppression {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Suppression, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RuleSuppression>();
}
