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
            Attributes, Value, element_type, is_abstract_role, is_content_editable, is_dom_element,
            is_hidden_from_screen_reader_in, is_interactive_element, is_interactive_role,
            is_non_interactive_element, is_non_interactive_role, is_presentation_role,
        },
        jsx_a11y_data::{FOCUS_HANDLERS, IMAGE_HANDLERS, KEYBOARD_HANDLERS, MOUSE_HANDLERS},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoNoninteractiveElementInteractions(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
pub struct Config {
    /// The handlers to check, the focus, image, keyboard and mouse ones by default.
    handlers: Option<Vec<String>>,
    /// For each element the attributes that it may have.
    #[serde(flatten)]
    elements: serde_json::Map<String, Json>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows mouse and keyboard handlers on elements that are not interactive.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers do not say that such an element can be used.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <li onClick={select} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button onClick={select} />
    /// ```
    NoNoninteractiveElementInteractions,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow handlers on non-interactive elements.",
);

impl Rule for NoNoninteractiveElementInteractions {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        if !is_dom_element(&element_type) {
            return;
        }
        // The settings of an element take these attributes and every spread away
        let allowed: Option<Vec<&str>> =
            self.0.elements.get(&element_type).map(|names| {
                names.as_array().into_iter().flatten().filter_map(Json::as_str).collect()
            });
        let attributes = match &allowed {
            Some(names) => Attributes::without(&element.attributes, names, ctx),
            None => Attributes::new(&element.attributes, ctx),
        };
        let has_handler = |name: &str| {
            attributes.has(name)
                && !matches!(attributes.value(name), Value::Null | Value::Undefined)
        };
        let has_handlers = match &self.0.handlers {
            Some(handlers) => handlers.iter().any(|name| has_handler(name)),
            None => [FOCUS_HANDLERS, IMAGE_HANDLERS, KEYBOARD_HANDLERS, MOUSE_HANDLERS]
                .into_iter()
                .flatten()
                .any(|name| has_handler(name)),
        };
        if !has_handlers
            || is_content_editable(attributes, ctx.source_text())
            || is_hidden_from_screen_reader_in(&element_type, attributes)
            || is_presentation_role(attributes)
        {
            return;
        }
        if is_interactive_element(&element_type, attributes)
            || is_interactive_role(attributes)
            || (!is_non_interactive_element(&element_type, attributes)
                && !is_non_interactive_role(&element_type, attributes))
            || is_abstract_role(&element_type, attributes)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Non-interactive elements should not be assigned mouse or keyboard event listeners.",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNoninteractiveElementInteractions>();
}
