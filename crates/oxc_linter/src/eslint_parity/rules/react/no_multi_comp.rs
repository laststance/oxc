use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::END,
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows more than one component in a file.
    ///
    /// The option `ignoreStateless` lets function components pass.
    ///
    /// ### Why is this bad?
    ///
    /// A file with one component is easier to find and to test.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Hello({ name }) {
    ///   return <div>Hello {name}</div>;
    /// }
    ///
    /// function HelloJohn() {
    ///   return <Hello name="John" />;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import { Hello } from "./Hello";
    ///
    /// function HelloJohn() {
    ///   return <Hello name="John" />;
    /// }
    /// ```
    NoMultiComp,
    react,
    restriction,
    config = NoMultiComp,
    version = "1.100.0",
    short_description = "Disallow more than one component in a file.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoMultiComp {
    /// Whether to count only class components.
    ignore_stateless: bool,
}

impl Rule for NoMultiComp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        let components = react.components().into_iter().map(|component| react.node(component.node));
        let counted = components.filter(|component| {
            let is_function = component.kind().is_function()
                || react.is_pragma_component_wrapper(*component, END);
            !(self.ignore_stateless && is_function)
        });
        for component in counted.skip(1) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Declare only one React component per file")
                    .with_label(component.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMultiComp>();
}
