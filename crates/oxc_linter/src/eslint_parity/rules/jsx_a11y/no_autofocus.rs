use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{attribute_name, is_dom_element, parent_element_type},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoAutofocus(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// Only checks HTML elements, and no components.
    #[serde(default, rename = "ignoreNonDOM")]
    ignore_non_dom: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `autoFocus` attribute.
    ///
    /// ### Why is this bad?
    ///
    /// Moving the focus on load confuses people who use a screen reader or a keyboard.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div autoFocus />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div />
    /// ```
    NoAutofocus,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow the `autoFocus` attribute.",
);

impl Rule for NoAutofocus {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        // React only knows this spelling
        if attribute_name(&attribute.name) != "autoFocus" {
            return;
        }
        if self.0.ignore_non_dom
            && !parent_element_type(node, ctx).is_some_and(|name| is_dom_element(&name))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "The autoFocus prop should not be used, as it can reduce usability and accessibility for users.",
            )
            .with_label(attribute.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAutofocus>();
}
