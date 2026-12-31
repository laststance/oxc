use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, CallExpression, Expression, JSXAttribute, JSXAttributeName, JSXAttributeValue,
        JSXElementName, ObjectPropertyKind, PropertyKey,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node, may_be_create_element},
        react_jsx::variable_in_context,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct StylePropObject(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config {
    /// Names of elements and components that may get any style.
    allow: Vec<String>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the value of `style` to be an object.
    ///
    /// ### Why is this bad?
    ///
    /// React reads `style` as an object. It throws for a string.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div style="color: 'red'" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div style={{ color: "red" }} />
    /// ```
    StylePropObject,
    react,
    suspicious,
    config = Config,
    version = "1.100.0",
    short_description = "Require the `style` prop to be an object.",
);

/// Whether the expression is a literal other than `null`.
fn is_non_null_literal(expression: &Expression) -> bool {
    matches!(
        expression,
        Expression::StringLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
    )
}

fn report(span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn("Style prop value must be an object").with_label(span));
}

/// `checkIdentifiers`: reports a name that was first declared with a literal.
fn check_identifier(name: &str, span: Span, node: NodeId, ctx: &LintContext) {
    let scopes = ctx.scope_manager();
    let Some(variable) = variable_in_context(scopes, node, name, ctx) else { return };
    let Some(definition) = scopes.variables[variable].defs.first() else { return };
    if let AstKind::VariableDeclarator(declarator) = ctx.nodes().kind(definition.node)
        && declarator
            .init
            .as_ref()
            .is_some_and(|init| is_non_null_literal(init.without_parentheses()))
    {
        report(span, ctx);
    }
}

/// The value of the first property with the name `style` in the props of a call, unless the first
/// argument is an allowed name.
fn style_of<'b, 'a>(
    call: &'b CallExpression<'a>,
    allowed: &FxHashSet<&str>,
) -> Option<&'b Expression<'a>> {
    let argument = |at: usize| {
        let argument = call.arguments.get(at).and_then(Argument::as_expression)?;
        Some(argument.without_parentheses())
    };
    if let Some(Expression::Identifier(component)) = argument(0)
        && allowed.contains(component.name.as_str())
    {
        return None;
    }
    let Expression::ObjectExpression(props) = argument(1)? else { return None };
    let is_style = |key: &PropertyKey| matches!(key, PropertyKey::StaticIdentifier(name) if name.name == "style");
    // A method comes first too, but its value is neither a name nor a literal. A computed key is
    // never a `StaticIdentifier`.
    let first = props.properties.iter().find(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => is_style(&property.key),
        ObjectPropertyKind::MethodProperty(method) => is_style(&method.key),
        ObjectPropertyKind::SpreadProperty(_) => false,
    })?;
    let ObjectPropertyKind::ObjectProperty(property) = first else { return None };
    Some(&property.value)
}

/// Reports a `style` attribute that is not an object, unless its element is allowed.
fn check_attribute<'a>(
    attribute: &JSXAttribute<'a>,
    node: NodeId,
    allowed: &FxHashSet<&str>,
    ctx: &LintContext<'a>,
) {
    let is_style = matches!(
        &attribute.name,
        JSXAttributeName::Identifier(name) if name.name == "style"
    );
    let Some(value) = &attribute.value else { return };
    if !is_style {
        return;
    }
    // Names with a dot or a colon are no strings in the original, so they are never allowed
    if let AstKind::JSXOpeningElement(element) = ctx.nodes().parent_kind(node) {
        let name = match &element.name {
            JSXElementName::Identifier(name) => Some(name.name.as_str()),
            JSXElementName::IdentifierReference(name) => Some(name.name.as_str()),
            JSXElementName::ThisExpression(_) => Some("this"),
            _ => None,
        };
        if name.is_some_and(|name| allowed.contains(name)) {
            return;
        }
    }
    let JSXAttributeValue::ExpressionContainer(container) = value else {
        report(attribute.span, ctx);
        return;
    };
    match container.expression.as_expression().map(Expression::without_parentheses) {
        Some(expression) if is_non_null_literal(expression) => report(attribute.span, ctx),
        Some(Expression::Identifier(identifier)) => {
            check_identifier(&identifier.name, identifier.span, node, ctx);
        }
        _ => {}
    }
}

impl Rule for StylePropObject {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let allowed: FxHashSet<&str> = self.0.allow.iter().map(String::as_str).collect();
        // Calls with a `style` that is reported if they call `createElement`
        let mut calls = FxHashSet::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::JSXAttribute(attribute) => {
                    check_attribute(attribute, node.id(), &allowed, ctx);
                }
                AstKind::CallExpression(call)
                    if may_be_create_element(&call.callee)
                        && style_of(call, &allowed).is_some_and(|style| {
                            let style = style.without_parentheses();
                            matches!(style, Expression::Identifier(_)) || is_non_null_literal(style)
                        }) =>
                {
                    calls.insert(call.span);
                }
                _ => {}
            }
        }
        if calls.is_empty() {
            return;
        }
        let react = ctx.react();
        let confirmed: FxHashSet<Span> = react
            .nodes()
            .filter(|node| {
                node.is(Kind::CallExpression)
                    && calls.contains(&node.span())
                    && react.is_create_element(*node)
            })
            .map(Node::span)
            .collect();
        for node in ctx.nodes() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            if !confirmed.contains(&call.span) {
                continue;
            }
            match style_of(call, &allowed).map(Expression::without_parentheses) {
                Some(Expression::Identifier(identifier)) => {
                    check_identifier(&identifier.name, identifier.span, node.id(), ctx);
                }
                Some(style) => report(style.span(), ctx),
                None => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StylePropObject>();
}
