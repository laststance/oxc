use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{Attributes, Value, is_dom_element},
        nextjs::element_name,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MouseEventsHaveKeyEvents(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Handlers that need `onFocus`, `onMouseOver` by default.
    hover_in_handlers: Option<Vec<String>>,
    /// Handlers that need `onBlur`, `onMouseOut` by default.
    hover_out_handlers: Option<Vec<String>>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `onFocus` next to `onMouseOver`, and `onBlur` next to `onMouseOut`.
    ///
    /// ### Why is this bad?
    ///
    /// Keyboard users cannot hover.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div onMouseOver={show} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div onMouseOver={show} onFocus={show} />
    /// ```
    MouseEventsHaveKeyEvents,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require focus events next to hover events.",
);

impl Rule for MouseEventsHaveKeyEvents {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        // The name as written, without the settings of the plugin
        if !element_name(&element.name).is_some_and(is_dom_element) {
            return;
        }
        let attributes = Attributes::new(&element.attributes, ctx);
        let check = |handlers: &Option<Vec<String>>, fallback: &str, needed: &str| {
            let has_value = |handler: &str| {
                !matches!(attributes.value(handler), Value::Null | Value::Undefined)
            };
            let handler = match handlers {
                Some(handlers) => handlers.iter().map(String::as_str).find(|name| has_value(name)),
                None => Some(fallback).filter(|name| has_value(name)),
            };
            let Some(handler) = handler else { return };
            if has_value(needed) {
                return;
            }
            let Some(prop) = attributes.get(handler) else { return };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "{handler} must be accompanied by {needed} for accessibility."
                ))
                .with_label(prop.span()),
            );
        };
        check(&self.0.hover_in_handlers, "onMouseOver", "onFocus");
        check(&self.0.hover_out_handlers, "onMouseOut", "onBlur");
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MouseEventsHaveKeyEvents>();
}
