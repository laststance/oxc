use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Expression, JSXAttributeName, JSXAttributeValue, JSXElementName, JSXExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            ecma_regex::EcmaRegex,
            minimatch::{GlobOptions, Minimatch},
            react_jsx::expression_span,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone)]
pub struct JsxHandlerNames(Box<Settings>);

#[derive(Debug, Clone)]
struct Settings {
    handler_prefix: Option<String>,
    prop_prefix: Option<String>,
    /// How the function of a handler prop is named.
    handler: Option<EcmaRegex>,
    /// How a handler prop is named.
    prop: Option<EcmaRegex>,
    check_local_variables: bool,
    check_inline_function: bool,
    ignore_component_names: Vec<String>,
}

/// A prefix, or `false` to not check it.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Prefix {
    Name(String),
    Enabled(bool),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase")]
struct Config {
    /// How the name of a handler function starts, `"handle"` by default.
    event_handler_prefix: Option<Prefix>,
    /// How the name of a handler prop starts, `"on"` by default.
    event_handler_prop_prefix: Option<Prefix>,
    /// Also check handlers that are not members of an object.
    check_local_variables: bool,
    /// Also check the function that an inline arrow function calls.
    check_inline_function: bool,
    /// `minimatch` patterns of components that are not checked.
    ignore_component_names: Vec<String>,
}

impl Settings {
    /// Compiles the two patterns that the original builds from the prefixes.
    fn new(config: Config) -> Result<Self, String> {
        let prefix = |option: Option<Prefix>, fallback: &str| match option {
            Some(Prefix::Enabled(false)) => None,
            Some(Prefix::Name(name)) if !name.is_empty() => Some(name),
            _ => Some(fallback.to_string()),
        };
        let handler_prefix = prefix(config.event_handler_prefix, "handle");
        let prop_prefix = prefix(config.event_handler_prop_prefix, "on");
        let props = prop_prefix.as_deref().unwrap_or_default();
        let handler = handler_prefix
            .as_ref()
            .map(|name| {
                let pattern = format!(r"^((props\.{props})|((.*\.)?{name}))[0-9]*[A-Z].*$");
                EcmaRegex::new(&pattern, "")
            })
            .transpose()?;
        let prop = prop_prefix
            .as_ref()
            .map(|name| EcmaRegex::new(&format!("^({name}[A-Z].*|ref)$"), ""))
            .transpose()?;
        Ok(Self {
            handler_prefix,
            prop_prefix,
            handler,
            prop,
            check_local_variables: config.check_local_variables,
            check_inline_function: config.check_inline_function,
            ignore_component_names: config.ignore_component_names,
        })
    }
}

impl Default for JsxHandlerNames {
    fn default() -> Self {
        let settings = Settings::new(Config::default()).expect("the default prefixes are patterns");
        Self(Box::new(settings))
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces the names of event handler props and of the functions passed to them.
    ///
    /// ### Why is this bad?
    ///
    /// With one convention a reader can tell what calls what.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <MyComponent onChange={this.doSomething} />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <MyComponent onChange={this.handleChange} />;
    /// ```
    JsxHandlerNames,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce event handler naming conventions in JSX.",
);

/// The function that an arrow function calls in its body, if the body is a call.
fn callee_of_body<'b, 'a>(expression: &'b Expression<'a>) -> Option<&'b Expression<'a>> {
    let Expression::ArrowFunctionExpression(arrow) = expression else { return None };
    match arrow.get_expression()?.without_parentheses() {
        Expression::CallExpression(call) => Some(&call.callee),
        Expression::NewExpression(call) => Some(&call.callee),
        _ => None,
    }
}

fn is_member(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::StaticMemberExpression(_)
            | Expression::ComputedMemberExpression(_)
            | Expression::PrivateFieldExpression(_)
    )
}

impl Rule for JsxHandlerNames {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        Settings::new(config)
            .map(|settings| Self(Box::new(settings)))
            .map_err(serde::de::Error::custom)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let settings = &*self.0;
        let Some(JSXAttributeValue::ExpressionContainer(container)) = &attribute.value else {
            return;
        };
        let expression = match &container.expression {
            JSXExpression::EmptyExpression(_) => None,
            expression => Some(expression.to_expression().without_parentheses()),
        };
        let is_inline = matches!(expression, Some(Expression::ArrowFunctionExpression(_)));
        if !settings.check_inline_function && is_inline {
            return;
        }
        let callee = expression.and_then(callee_of_body);
        if !settings.check_local_variables {
            let is_on_object = if is_inline {
                callee.is_some_and(is_member)
            } else {
                expression.is_some_and(is_member)
            };
            if !is_on_object {
                return;
            }
        }
        if !settings.ignore_component_names.is_empty() {
            let AstKind::JSXOpeningElement(element) = ctx.nodes().parent_kind(node.id()) else {
                return;
            };
            let component = match &element.name {
                JSXElementName::Identifier(name) => name.name.as_str(),
                JSXElementName::IdentifierReference(name) => name.name.as_str(),
                JSXElementName::ThisExpression(_) => "this",
                // The original crashes on `a.b` and `a:b` with a list of names
                _ => return,
            };
            let is_ignored = |pattern: &String| {
                Minimatch::version_3(pattern, GlobOptions::default()).matches(component)
            };
            if settings.ignore_component_names.iter().any(is_ignored) {
                return;
            }
        }

        let key = match &attribute.name {
            JSXAttributeName::Identifier(name) => name.name.as_str(),
            JSXAttributeName::NamespacedName(_) => "[object Object]",
        };
        // Without a callee the original takes the text of the whole file
        let text = if is_inline && settings.check_inline_function {
            callee.map_or_else(
                || ctx.source_text(),
                |callee| ctx.source_range(callee.without_parentheses().span()),
            )
        } else {
            ctx.source_range(expression_span(&container.expression))
        };
        let value: String = text.chars().filter(|char| !is_whitespace(*char)).collect();
        let value = value
            .strip_prefix("this.")
            .unwrap_or_else(|| value.rfind("::").map_or(value.as_str(), |at| &value[at + 2..]));
        if key == "ref" {
            return;
        }

        let is_handler_prop = settings.prop.as_ref().map(|regex| regex.is_match(key));
        let is_handler_name = settings.handler.as_ref().map(|regex| regex.is_match(value));
        let message = if is_handler_prop == Some(true) && is_handler_name == Some(false) {
            format!(
                "Handler function for {key} prop key must be a camelCase name beginning with '{}' only",
                settings.handler_prefix.as_deref().unwrap_or_default()
            )
        } else if is_handler_name == Some(true) && is_handler_prop == Some(false) {
            let prefix = settings.prop_prefix.as_deref().unwrap_or_default();
            format!("Prop key for {value} must begin with '{prefix}'")
        } else {
            return;
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<JsxHandlerNames>();
}
