use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{
            Attributes, Value, element_type, is_disabled_element, is_dom_element,
            is_hidden_from_screen_reader, is_interactive_element, is_interactive_role,
            is_non_interactive_element, is_non_interactive_role, is_presentation_role,
        },
        jsx_a11y_data::{KEYBOARD_HANDLERS, MOUSE_HANDLERS},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct InteractiveSupportsFocus(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config {
    /// Roles that have to be in the tab order, not only focusable.
    tabbable: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an element with an interactive role and a handler to take the focus.
    ///
    /// ### Why is this bad?
    ///
    /// Keyboard users cannot reach it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div role="button" onClick={save} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div role="button" onClick={save} tabIndex="0" />
    /// ```
    InteractiveSupportsFocus,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require focus on interactive elements.",
);

impl Rule for InteractiveSupportsFocus {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        // Only an element with a `role` can be reported
        if attributes.get("role").is_none() {
            return;
        }
        let Some(element_type) = element_type(element, ctx) else { return };
        if !is_dom_element(&element_type)
            || !(attributes.has_any(MOUSE_HANDLERS) || attributes.has_any(KEYBOARD_HANDLERS))
            || is_disabled_element(attributes)
            || is_hidden_from_screen_reader(&element_type, &element.attributes, ctx)
            || is_presentation_role(attributes)
        {
            return;
        }
        if !is_interactive_role(attributes)
            || is_interactive_element(&element_type, attributes)
            || is_non_interactive_element(&element_type, attributes)
            || is_non_interactive_role(&element_type, attributes)
            || attributes.tab_index() != Value::Undefined
        {
            return;
        }
        let role = attributes.literal("role");
        let need = if matches!(&role, Value::String(name) if self.0.tabbable.contains(name)) {
            "tabbable"
        } else {
            "focusable"
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Elements with the '{}' interactive role must be {need}.",
                role.text()
            ))
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<InteractiveSupportsFocus>();
}
