use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value as Json;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, Value, element_type, is_dom_element, is_interactive_element,
        is_interactive_role, is_non_literal_property, tab_index_of,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoNoninteractiveTabindex(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Roles that may have a `tabIndex`.
    roles: Vec<String>,
    /// Elements that may have a `tabIndex`.
    tags: Vec<String>,
    /// `true` leaves elements alone whose role is an expression.
    allow_expression_values: Json,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `tabIndex` on elements that are not interactive.
    ///
    /// ### Why is this bad?
    ///
    /// Keyboard users stop on an element that does nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div tabIndex="0" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button tabIndex="0" />
    /// ```
    NoNoninteractiveTabindex,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `tabIndex` on non-interactive elements.",
);

impl Rule for NoNoninteractiveTabindex {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        let Some(prop) = attributes.get("tabIndex") else { return };
        let tab_index = tab_index_of(&prop, ctx);
        if tab_index == Value::Undefined {
            return;
        }
        let Some(element_type) = element_type(element, ctx).filter(|name| is_dom_element(name))
        else {
            return;
        };
        if self.0.tags.contains(&element_type)
            || matches!(attributes.literal("role"), Value::String(role)
                if self.0.roles.contains(&role))
            || (self.0.allow_expression_values == Json::Bool(true)
                && is_non_literal_property(attributes, "role"))
            || is_interactive_element(&element_type, attributes)
            || is_interactive_role(attributes)
        {
            return;
        }
        if tab_index.number() >= 0.0 {
            ctx.diagnostic(
                OxcDiagnostic::warn("`tabIndex` should only be declared on interactive elements.")
                    .with_label(prop.span()),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNoninteractiveTabindex>();
}
