use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        jsx_a11y::{self, Prop},
        react::{JsValue, Kind, Node, is_object_method},
        react_presence::may_have_elements,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `type` attribute with a valid value on every `button` element.
    ///
    /// The options `button`, `submit` and `reset` each allow or forbid one value. All three are allowed by default.
    ///
    /// ### Why is this bad?
    ///
    /// The default type of a button is `submit`. A button without a type sends the form around it, which is rarely wanted in a React app.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const missing = <button>Hello</button>;
    /// const invalid = <button type="foo">Hello</button>;
    /// const unknown = <button type={foo}>Hello</button>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const plain = <button type="button">Hello</button>;
    /// const either = <button type={condition ? "button" : "submit"}>Hello</button>;
    /// ```
    ButtonHasType,
    react,
    restriction,
    config = ButtonHasType,
    version = "1.100.0",
    short_description = "Require an explicit `type` attribute on `button` elements.",
);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ButtonHasType {
    /// Whether `type="button"` is allowed.
    button: bool,
    /// Whether `type="submit"` is allowed.
    submit: bool,
    /// Whether `type="reset"` is allowed.
    reset: bool,
}

impl Default for ButtonHasType {
    fn default() -> Self {
        Self { button: true, submit: true, reset: true }
    }
}

impl Rule for ButtonHasType {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_have_elements(ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXElement, Kind::CallExpression]) {
            match node.kind() {
                Kind::JSXElement => self.check_element(node, ctx),
                Kind::CallExpression if react.is_create_element(node) => {
                    self.check_create_element(node, ctx);
                }
                _ => {}
            }
        }
    }
}

impl ButtonHasType {
    /// Checks `<button type="button" />`.
    fn check_element(&self, element: Node, ctx: &LintContext) {
        let Some(opening) = element.get("openingElement") else { return };
        if opening.get("name").and_then(Node::name) != Some("button") {
            return;
        }
        let Some(attribute) = find_type(opening) else {
            report_missing(element, ctx);
            return;
        };
        let value = match attribute.get("value") {
            // `<button type />`
            None => "true".into(),
            Some(value) => match value.kind() {
                Kind::Literal => literal_text(&value.value()),
                Kind::JSXElement => "null".into(),
                Kind::JSXFragment => fragment_text(attribute, ctx),
                Kind::JSXExpressionContainer => {
                    if let Some(expression) = value.get("expression") {
                        self.check_expression(element, expression, ctx);
                    }
                    return;
                }
                // The value of a property in `{...{ type: value }}`
                _ => {
                    self.check_expression(element, value, ctx);
                    return;
                }
            },
        };
        self.check_value(element, &value, ctx);
    }

    /// Checks `React.createElement("button", { type: "button" })`.
    fn check_create_element(&self, call: Node, ctx: &LintContext) {
        let mut arguments = call.nodes("arguments");
        let is_button = arguments
            .next()
            .is_some_and(|tag| tag.is(Kind::Literal) && tag.value().as_str() == Some("button"));
        if !is_button {
            return;
        }
        let property =
            arguments.next().filter(|props| props.is(Kind::ObjectExpression)).and_then(|props| {
                props.nodes("properties").find(|property| has_key(*property, "type"))
            });
        match property.and_then(|property| property.get("value")) {
            Some(value) => self.check_expression(call, value, ctx),
            None => report_missing(call, ctx),
        }
    }

    /// Checks a value in braces, and both sides of `a ? b : c`.
    fn check_expression(&self, button: Node, expression: Node, ctx: &LintContext) {
        if expression.is(Kind::ConditionalExpression) {
            for side in ["consequent", "alternate"].iter().filter_map(|side| expression.get(side)) {
                self.check_expression(button, side, ctx);
            }
            return;
        }
        let is_literal = matches!(expression.kind(), Kind::Literal | Kind::TemplateLiteral);
        match expression.static_name().filter(|_| is_literal) {
            Some(value) => self.check_value(button, &value, ctx),
            None => ctx.diagnostic(
                OxcDiagnostic::warn("The button type attribute must be specified by a static string or a trivial ternary expression")
                    .with_label(expression.span()),
            ),
        }
    }

    fn check_value(&self, button: Node, value: &str, ctx: &LintContext) {
        let is_allowed = match value {
            "button" => self.button,
            "submit" => self.submit,
            "reset" => self.reset,
            // The original asks `value in options`
            value => is_object_method(value),
        };
        if !is_allowed {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "\"{value}\" is an invalid value for button type attribute"
                ))
                .with_label(button.span()),
            );
        }
    }
}

fn report_missing(button: Node, ctx: &LintContext) {
    ctx.diagnostic(
        OxcDiagnostic::warn("Missing an explicit type attribute for button")
            .with_label(button.span()),
    );
}

/// `getProp(attributes, 'type')`: the attribute, or the property of an object that is spread.
fn find_type<'c, 'a>(opening: Node<'c, 'a>) -> Option<Node<'c, 'a>> {
    let is_type = |name: Option<&str>| name.is_some_and(|name| name.cow_to_uppercase() == "TYPE");
    opening.nodes("attributes").find_map(|attribute| {
        if attribute.is(Kind::JSXAttribute) {
            return is_type(attribute.get("name")?.name()).then_some(attribute);
        }
        let object =
            attribute.get("argument").filter(|object| object.is(Kind::ObjectExpression))?;
        object.nodes("properties").find(|property| {
            property.is(Kind::Property)
                && property
                    .get("key")
                    .is_some_and(|key| key.is(Kind::Identifier) && is_type(key.name()))
        })
    })
}

/// Whether the property has this name as an identifier, also as `[name]`.
fn has_key(property: Node, name: &str) -> bool {
    property.get("key").and_then(Node::name) == Some(name)
}

/// What `jsx-ast-utils` gives for a literal. It turns `"TRUE"` into `true`.
fn literal_text(value: &JsValue) -> CompactStr {
    let text = value.to_text();
    match text.cow_to_lowercase().as_ref() {
        "true" => "true".into(),
        "false" => "false".into(),
        _ => text,
    }
}

/// What `jsx-ast-utils` gives for `type=<></>`, which is the source of the fragment.
fn fragment_text(attribute: Node, ctx: &LintContext) -> CompactStr {
    let span: Span = attribute.span();
    ctx.nodes()
        .iter()
        .find_map(|node| match node.kind() {
            AstKind::JSXAttribute(attribute) if attribute.span() == span => {
                Some(jsx_a11y::literal_prop_value(&Prop::Attribute(attribute), ctx).text().into())
            }
            _ => None,
        })
        .unwrap_or_else(|| "".into())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ButtonHasType>();
}
