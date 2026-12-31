use oxc_macros::declare_oxc_lint;
use oxc_react_compiler::ErrorCategory;

use crate::{
    context::LintContext,
    eslint_parity::utils::react_compiler_lint::{CompilerOptions, check},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct UnsupportedSyntax(CompilerOptions);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports syntax that the React Compiler will never support, such as `eval`.
    ///
    /// ### Why is this bad?
    ///
    /// The compiler cannot know what such code does, so it skips the component.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function App() {
    ///   eval("props.x = true");
    ///   return <div />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function App(props) {
    ///   return <div hidden={props.x} />;
    /// }
    /// ```
    UnsupportedSyntax,
    react,
    correctness,
    config = CompilerOptions,
    version = "1.100.0",
    short_description = "Disallow syntax that the React Compiler does not plan to support.",
);

impl Rule for UnsupportedSyntax {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<CompilerOptions>>(value)
            .map(|options| Self(options.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        check(ctx, ErrorCategory::UnsupportedSyntax, &self.0);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UnsupportedSyntax>();
}
