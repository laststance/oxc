use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{
            NoOptions, Prop, Value, aria_property, attribute_name, literal_prop_value, prop_value,
        },
        jsx_a11y_data::AriaValue,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AriaProptypes;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `aria-*` attributes to have a value of the type that ARIA gives them.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers ignore a value that they cannot read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div aria-hidden="yes" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div aria-hidden="true" />
    /// ```
    AriaProptypes,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Enforce valid values of ARIA attributes.",
);

impl Rule for AriaProptypes {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let name = attribute_name(&attribute.name);
        let Some(property) = aria_property(&name.cow_to_lowercase()) else { return };
        let prop = Prop::Attribute(attribute);
        if matches!(prop_value(&prop, ctx), Value::Null | Value::Undefined) {
            return;
        }
        let value = literal_prop_value(&prop, ctx);
        // It is not written out
        if value == Value::Null {
            return;
        }
        // The original also means to let `undefined` through for some properties, but it reads
        // `allowUndefined` where `aria-query` writes `allowundefined`
        if is_valid(&value, property.kind, property.values) {
            return;
        }
        let permitted = || {
            property
                .values
                .iter()
                .map(|value| match value {
                    AriaValue::Text(text) => (*text).to_string(),
                    AriaValue::Bool(value) => value.to_string(),
                })
                .collect::<Vec<_>>()
                .join(",")
        };
        let message = match property.kind {
            "tristate" => {
                format!("The value for {name} must be a boolean or the string \"mixed\".")
            }
            "token" => format!(
                "The value for {name} must be a single token from the following: {}.",
                permitted()
            ),
            "tokenlist" => format!(
                "The value for {name} must be a list of one or more tokens from the following: {}.",
                permitted()
            ),
            "idlist" => format!(
                "The value for {name} must be a list of strings that represent DOM element IDs (idlist)"
            ),
            "id" => {
                format!("The value for {name} must be a string that represents a DOM element ID")
            }
            kind => format!("The value for {name} must be a {kind}."),
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span));
    }
}

/// `validityCheck`.
fn is_valid(value: &Value, kind: &str, permitted: &[AriaValue]) -> bool {
    let is_permitted = |token: &str| {
        permitted.iter().any(|value| matches!(value, AriaValue::Text(text) if *text == token))
    };
    match (kind, value) {
        ("boolean", value) => matches!(value, Value::Bool(_)),
        ("string" | "id" | "idlist", value) => matches!(value, Value::String(_)),
        ("tristate", Value::Bool(_)) => true,
        ("tristate", Value::String(text)) => text == "mixed",
        ("integer" | "number", Value::Bool(_)) => false,
        ("integer" | "number", value) => !value.number().is_nan(),
        ("token", Value::String(text)) => is_permitted(&text.cow_to_lowercase()),
        ("token", Value::Bool(value)) => {
            permitted.iter().any(|one| matches!(one, AriaValue::Bool(other) if other == value))
        }
        ("tokenlist", Value::String(text)) => {
            text.split(' ').all(|token| is_permitted(&token.cow_to_lowercase()))
        }
        _ => false,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AriaProptypes>();
}
