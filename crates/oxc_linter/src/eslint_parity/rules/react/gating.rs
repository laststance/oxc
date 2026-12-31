use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Gating(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a wrong flag in a `"use memo if(flag)"` directive.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler turns the function off, because it cannot read the flag.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// // { "dynamicGating": { "source": "flags" } }
    /// function App() {
    ///   "use memo if(true)";
    ///   return <div />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// // { "dynamicGating": { "source": "flags" } }
    /// function App() {
    ///   "use memo if(isOn)";
    ///   return <div />;
    /// }
    /// ```
    Gating,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Validate the configuration of gating mode.",
);

impl Rule for Gating {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::Gating, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Gating>();
}
