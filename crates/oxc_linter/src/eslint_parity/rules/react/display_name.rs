use indexmap::IndexMap;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use rustc_hash::FxBuildHasher;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{END, Kind, Node, React, RuleComponents},
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a name for each component, so that debugging tools can show it.
    ///
    /// A name in the code counts too, as in `function Hello() {}`. Turn that off with `ignoreTranspilerName`. The option `checkContextObjects` also asks for a name on each `createContext` result.
    ///
    /// ### Why is this bad?
    ///
    /// React DevTools and error messages show a component without a name as `Anonymous`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// export default (props) => {
    ///   return <div>Hello {props.name}</div>;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// export default function Hello(props) {
    ///   return <div>Hello {props.name}</div>;
    /// }
    /// ```
    DisplayName,
    react,
    pedantic,
    config = DisplayName,
    version = "1.100.0",
    short_description = "Require a name for each component.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct DisplayName {
    /// Whether only a `displayName` counts, and no name in the code.
    ignore_transpiler_name: bool,
    /// Whether the results of `createContext` need a `displayName` too.
    check_context_objects: bool,
}

/// Set once the rule found the name of a component.
#[derive(Default)]
struct HasName(bool);

/// Results of `createContext` by the name of their variable, and whether they have a name.
type Contexts<'c> = IndexMap<Option<&'c str>, (Span, bool), FxBuildHasher>;

impl Rule for DisplayName {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !self.check_context_objects && !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        let checks_contexts = self.check_context_objects && react.react_version() >= (16, 3, 0);
        if !checks_contexts && !react.has_components() {
            return;
        }
        let mut contexts = Contexts::default();
        let mut components = RuleComponents::<HasName>::new(react);
        for node in react.nodes_of([
            Kind::ExpressionStatement,
            Kind::VariableDeclarator,
            Kind::PropertyDefinition,
            Kind::MethodDefinition,
            Kind::MemberExpression,
            Kind::FunctionDeclaration,
            Kind::FunctionExpression,
            Kind::ArrowFunctionExpression,
            Kind::ClassDeclaration,
            Kind::ClassExpression,
            Kind::ObjectExpression,
            Kind::CallExpression,
        ]) {
            let now = node.enter();
            let has_name_in_code =
                |node: Node| !self.ignore_transpiler_name && has_transpiler_name(react, node);
            let named = match node.kind() {
                Kind::ExpressionStatement if checks_contexts => {
                    if let Some(name) = assigned_context(node) {
                        contexts.insert(name, (node.span(), false));
                    }
                    continue;
                }
                Kind::VariableDeclarator if checks_contexts => {
                    if node.get("init").is_some_and(|init| is_create_context(init)) {
                        let name = node.get("id").and_then(Node::name);
                        contexts.insert(name, (node.span(), false));
                    }
                    continue;
                }
                Kind::PropertyDefinition => node.is_display_name_declaration().then_some(node),
                Kind::MethodDefinition => {
                    node.get("key").is_some_and(Node::is_display_name_declaration).then_some(node)
                }
                Kind::MemberExpression => {
                    if !node.get("property").is_some_and(Node::is_display_name_declaration) {
                        continue;
                    }
                    if let Some(object) = node.object_name()
                        && let Some((_, has_name)) = contexts.get_mut(&Some(object))
                    {
                        *has_name = true;
                    }
                    components.add_related(node).map(Node::unwrap_as)
                }
                kind if kind.is_function_like() => {
                    let is_named = has_name_in_code(node) && components.get(node, now).is_some();
                    is_named.then_some(node)
                }
                kind if kind.is_class() => has_name_in_code(node).then_some(node),
                Kind::ObjectExpression if react.is_es5_component(node) => {
                    let is_named = has_name_in_code(node)
                        || node.nodes("properties").any(|property| {
                            property.get("key").is_some_and(Node::is_display_name_declaration)
                        });
                    is_named.then_some(node)
                }
                Kind::CallExpression => {
                    let function = node
                        .nodes("arguments")
                        .next()
                        .filter(|argument| argument.kind().is_function_like_expression());
                    let Some(function) = function else { continue };
                    // The original reports `memo(forwardRef(...))` once, at the outer call
                    let is_named = react.is_pragma_component_wrapper(node, now)
                        && (react.pragma_component_wrapper(node, now).is_some()
                            || has_name_in_code(function))
                        && components.get(node, now).is_some();
                    is_named.then_some(node)
                }
                _ => continue,
            };
            if let Some(named) = named
                && let Some(has_name) = components.set(named, now)
            {
                has_name.0 = true;
            }
        }

        // These versions of React find the name inside of a nested `memo`
        let shows_nested_names = matches!(
            react.react_version(),
            (0, 14, 10..) | (15, 7.., _) | (16, 12.., _) | (17.., _, _)
        );
        for component in react.components() {
            let component = react.node(component.node);
            if components.data(component).is_some_and(|has_name| has_name.0)
                || (shows_nested_names && is_nested_memo(react, component))
            {
                continue;
            }
            ctx.diagnostic(
                OxcDiagnostic::warn("Component definition is missing display name")
                    .with_label(component.span()),
            );
        }
        for (span, has_name) in contexts.into_values() {
            if !has_name {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Context definition is missing display name")
                        .with_label(span),
                );
            }
        }
    }
}

/// Whether a compiler finds a name for the component in the code around it.
fn has_transpiler_name(react: React, node: Node) -> bool {
    let parent = node.parent();
    let owner = parent.and_then(Node::parent);
    match node.kind() {
        Kind::ObjectExpression => owner.is_some_and(|owner| match owner.kind() {
            Kind::VariableDeclarator => true,
            Kind::AssignmentExpression => !owner.get("left").is_some_and(|left| {
                left.object_name() == Some("module") && left.property_name() == Some("exports")
            }),
            _ => false,
        }),
        _ if node.get("id").is_some_and(|id| id.name().is_some())
            && !node.is(Kind::ArrowFunctionExpression) =>
        {
            true
        }
        Kind::FunctionExpression | Kind::ArrowFunctionExpression => {
            parent.is_some_and(|parent| {
                matches!(parent.kind(), Kind::VariableDeclarator | Kind::Property)
            }) && !owner.is_some_and(|owner| react.is_es5_component(owner))
        }
        _ => false,
    }
}

/// Whether the node is `createContext(...)` or `React.createContext(...)`.
fn is_create_context(node: Node) -> bool {
    node.get("callee").is_some_and(|callee| {
        (node.is(Kind::CallExpression) && callee.name() == Some("createContext"))
            || (callee.is(Kind::MemberExpression)
                && callee.property_name() == Some("createContext"))
    })
}

/// Name of the variable in `a = createContext()`, or `Some(None)` if the target has no name.
#[expect(clippy::option_option, reason = "the original stores contexts without a name too")]
fn assigned_context<'c>(statement: Node<'c, '_>) -> Option<Option<&'c str>> {
    let assignment = statement.get("expression")?;
    let is_context = assignment.is(Kind::AssignmentExpression)
        && assignment.string("operator") == Some("=")
        && assignment
            .get("right")
            .is_some_and(|right| right.is(Kind::CallExpression) && is_create_context(right));
    is_context.then(|| assignment.get("left").and_then(Node::name))
}

/// Whether the component is `memo(forwardRef(...))`.
fn is_nested_memo(react: React, node: Node) -> bool {
    node.is(Kind::CallExpression)
        && node.nodes("arguments").next().is_some_and(|it| it.is(Kind::CallExpression))
        && react.is_pragma_component_wrapper(node, END)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DisplayName>();
}
