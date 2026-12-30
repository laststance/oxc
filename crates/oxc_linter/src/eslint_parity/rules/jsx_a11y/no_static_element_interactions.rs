use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value as Json;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{
            Attributes, Value, element_type, is_abstract_role, is_dom_element,
            is_hidden_from_screen_reader, is_interactive_element, is_interactive_role,
            is_non_interactive_element, is_non_interactive_role, is_non_literal_property,
            is_presentation_role,
        },
        jsx_a11y_data::{FOCUS_HANDLERS, KEYBOARD_HANDLERS, MOUSE_HANDLERS},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoStaticElementInteractions(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// The handlers to check, the focus, keyboard and mouse ones by default.
    handlers: Option<Vec<String>>,
    /// `true` leaves elements alone whose role is an expression.
    allow_expression_values: Json,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows handlers on elements without a meaning, such as `div`, unless they have a role.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers do not say that such an element can be used.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div onClick={open} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div role="button" onClick={open} />
    /// ```
    NoStaticElementInteractions,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow handlers on static elements.",
);

impl Rule for NoStaticElementInteractions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        let has_handler = |name: &str| {
            attributes.has(name)
                && !matches!(attributes.value(name), Value::Null | Value::Undefined)
        };
        let has_handlers = match &self.0.handlers {
            Some(handlers) => handlers.iter().any(|name| has_handler(name)),
            None => [FOCUS_HANDLERS, KEYBOARD_HANDLERS, MOUSE_HANDLERS]
                .into_iter()
                .flatten()
                .any(|name| has_handler(name)),
        };
        if !has_handlers {
            return;
        }
        let Some(element_type) = element_type(element, ctx).filter(|name| is_dom_element(name))
        else {
            return;
        };
        if is_hidden_from_screen_reader(&element_type, &element.attributes, ctx)
            || is_presentation_role(attributes)
            || is_interactive_element(&element_type, attributes)
            || is_interactive_role(attributes)
            || is_non_interactive_element(&element_type, attributes)
            || is_non_interactive_role(&element_type, attributes)
            || is_abstract_role(&element_type, attributes)
            || (self.0.allow_expression_values == Json::Bool(true)
                && is_non_literal_property(attributes, "role"))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Avoid non-native interactive elements. If using native HTML is not possible, add an appropriate role and support for tabbing, mouse, keyboard, and touch inputs to an interactive content element.",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoStaticElementInteractions>();
}
