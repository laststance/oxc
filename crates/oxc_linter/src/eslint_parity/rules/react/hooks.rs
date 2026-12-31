use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Hooks(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports calls of Hooks that break the Rules of Hooks, as the React Compiler sees them. Unlike
    /// `rules-of-hooks`, it also follows a Hook that the code stores in a variable.
    ///
    /// ### Why is this bad?
    ///
    /// React finds the state of a Hook by the order of the calls. A Hook in a condition or a callback
    /// mixes up the state of all others.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Panel({ isOpen }) {
    ///   if (isOpen) {
    ///     useEffect(() => {});
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Panel({ isOpen }) {
    ///   useEffect(() => {
    ///     if (isOpen) {}
    ///   });
    /// }
    /// ```
    Hooks,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate the rules of hooks.",
);

impl Rule for Hooks {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Hooks, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Hooks>();
}
