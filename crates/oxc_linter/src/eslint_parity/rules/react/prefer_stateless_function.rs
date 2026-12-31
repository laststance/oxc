use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{JsValue, Kind, Node, React, RuleComponents},
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a function for a class component that uses no feature of a class.
    ///
    /// The rule leaves a class alone if it uses `this` for more than `props` and `context`, has other methods, or uses refs. The option `ignorePureComponents` also lets classes pass that extend `React.PureComponent`.
    ///
    /// ### Why is this bad?
    ///
    /// A function is shorter than a class and shows at once that the component keeps no state.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   render() {
    ///     return <div>{this.props.foo}</div>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Foo(props) {
    ///   return <div>{props.foo}</div>;
    /// }
    /// ```
    PreferStatelessFunction,
    react,
    style,
    config = PreferStatelessFunction,
    version = "1.100.0",
    short_description = "Require a function for a component that needs no class.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PreferStatelessFunction {
    /// Whether classes that extend `React.PureComponent` pass.
    ignore_pure_components: bool,
}

/// Set once the rule found something that only a class can do.
#[derive(Default)]
struct NeedsClass(bool);

impl Rule for PreferStatelessFunction {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        if !react.has_class_component() {
            return;
        }
        let mut components = RuleComponents::<NeedsClass>::new(react);
        for node in react.nodes_of([
            Kind::ClassDeclaration,
            Kind::ClassExpression,
            Kind::VariableDeclarator,
            Kind::MemberExpression,
            Kind::JSXAttribute,
            Kind::ReturnStatement,
        ]) {
            let is_this =
                |field: &str| node.get(field).is_some_and(|node| node.is(Kind::ThisExpression));
            let user = match node.kind() {
                Kind::ClassDeclaration | Kind::ClassExpression => {
                    let needs_class = (self.ignore_pure_components
                        && react.is_pure_component(node))
                        || node.nodes("decorators").next().is_some();
                    needs_class.then_some(node)
                }
                // `const { state } = this`
                Kind::VariableDeclarator => {
                    let uses_more = is_this("init")
                        && node.get("id").filter(|id| id.is(Kind::ObjectPattern)).is_some_and(
                            |id| {
                                id.nodes("properties").any(|property| {
                                    !matches!(property.key_name(), Some("props" | "context"))
                                })
                            },
                        );
                    uses_more.then_some(node)
                }
                Kind::MemberExpression if is_this("object") => {
                    let property = node.get("property");
                    let name = property.and_then(|it| {
                        it.name().map(Into::into).or_else(|| Some(it.value().to_text()))
                    });
                    let is_input = matches!(name.as_deref(), Some("props" | "context"));
                    (!is_input).then_some(node)
                }
                Kind::MemberExpression if node.property_name() == Some("childContextTypes") => {
                    components.add_related(node)
                }
                Kind::JSXAttribute => {
                    node.get("name").is_some_and(|name| name.text() == "ref").then_some(node)
                }
                Kind::ReturnStatement => is_invalid_render_return(react, node).then_some(node),
                _ => None,
            };
            if let Some(user) = user
                && let Some(needs_class) = components.set(user, node.enter())
            {
                needs_class.0 = true;
            }
        }
        for component in react.components() {
            let component = react.node(component.node);
            if !components.data(component).is_some_and(|needs_class| needs_class.0)
                && !component.component_properties().any(is_other_member)
                && (react.is_es5_component(component) || react.is_es6_component(component))
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Component should be written as a pure function")
                        .with_label(component.span()),
                );
            }
        }
    }
}

/// Whether `render` returns something that a function component of this React version cannot.
fn is_invalid_render_return(react: React, node: Node) -> bool {
    let method = react
        .scopes_around(node)
        .filter_map(|scope| react.block(scope)?.parent())
        .find(|owner| matches!(owner.kind(), Kind::MethodDefinition | Kind::Property));
    if method.and_then(|method| method.get("key")).and_then(Node::name) != Some("render") {
        return false;
    }
    // Function components can return `null` since React 15
    let allows_null = react.react_version() >= (15, 0, 0);
    let returns_null = node
        .get("argument")
        .is_some_and(|it| matches!(it.value(), JsValue::Null | JsValue::Bool(false)));
    !(react.is_returning(node, !allows_null, true) || (allows_null && returns_null))
}

/// Whether a member of a class has no counterpart in a function component.
fn is_other_member(member: Node) -> bool {
    match member.key_name() {
        Some("displayName" | "propTypes" | "contextTypes" | "defaultProps" | "render") => false,
        Some("props") if member.get("typeAnnotation").is_some() => false,
        _ => {
            let constructor = member
                .get("value")
                .filter(|_| member.string("kind") == Some("constructor"))
                .filter(|value| value.get("body").is_some());
            !constructor.is_some_and(only_calls_super)
        }
    }
}

/// Whether a constructor does no more than pass its parameters to `super`.
fn only_calls_super(constructor: Node) -> bool {
    let Some(body) = constructor.get("body") else { return false };
    let mut statements = body.nodes("body");
    let call = statements
        .next()
        .filter(|statement| statement.is(Kind::ExpressionStatement))
        .and_then(|statement| statement.get("expression"))
        .filter(|call| call.is(Kind::CallExpression))
        .filter(|call| call.get("callee").is_some_and(|callee| callee.is(Kind::Super)));
    let Some(call) = call else { return false };
    let mut parameters = constructor.nodes("params");
    if statements.next().is_some()
        || !parameters.all(|it| matches!(it.kind(), Kind::Identifier | Kind::RestElement))
    {
        return false;
    }
    let is_same_name = |one: Option<Node>, other: Option<Node>| {
        one.zip(other).is_some_and(|(one, other)| {
            one.is(Kind::Identifier) && other.is(Kind::Identifier) && one.name() == other.name()
        })
    };
    let passes_arguments = call.count("arguments") == 1
        && call.nodes("arguments").all(|argument| {
            argument.is(Kind::SpreadElement)
                && argument.get("argument").and_then(Node::name) == Some("arguments")
        });
    passes_arguments
        || (call.count("arguments") == constructor.count("params")
            && constructor.nodes("params").zip(call.nodes("arguments")).all(|(one, other)| {
                is_same_name(Some(one), Some(other))
                    || (one.is(Kind::RestElement)
                        && other.is(Kind::SpreadElement)
                        && is_same_name(one.get("argument"), other.get("argument")))
            }))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferStatelessFunction>();
}
