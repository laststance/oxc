use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, React},
    rule::{Rule, TupleRuleConfig},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one place for `propTypes`, `defaultProps`, `contextTypes`, `contextType`, `childContextTypes` and `displayName` of a class component.
    ///
    /// The first option names the place for all of them: `"static public field"` (the default), `"static getter"` or `"property assignment"`. The second option sets it for single properties.
    ///
    /// ### Why is this bad?
    ///
    /// These properties are easier to find if every class keeps them in the same place.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   static get childContextTypes() {
    ///     return { color: PropTypes.string };
    ///   }
    /// }
    /// MyComponent.displayName = "Hello";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class MyComponent extends React.Component {
    ///   static childContextTypes = { color: PropTypes.string };
    ///   static displayName = "Hello";
    /// }
    /// ```
    StaticPropertyPlacement,
    react,
    style,
    config = Config,
    version = "1.100.0",
    short_description = "Require one place for the static properties of a class component.",
);

#[derive(Debug, Default, Clone, Deserialize)]
pub struct StaticPropertyPlacement(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Place, Places);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
enum Place {
    /// `static a = 1` in the class.
    #[default]
    #[serde(rename = "static public field")]
    Field,
    /// `static get a() {}` in the class.
    #[serde(rename = "static getter")]
    Getter,
    /// `A.a = 1` behind the class.
    #[serde(rename = "property assignment")]
    Assignment,
}

/// Places of single properties.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Places {
    prop_types: Option<Place>,
    default_props: Option<Place>,
    child_context_types: Option<Place>,
    context_types: Option<Place>,
    context_type: Option<Place>,
    display_name: Option<Place>,
}

impl Rule for StaticPropertyPlacement {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([
            Kind::PropertyDefinition,
            Kind::MethodDefinition,
            Kind::MemberExpression,
        ]) {
            let place = match node.kind() {
                Kind::PropertyDefinition => Place::Field,
                Kind::MethodDefinition
                    if node.is_true("static") && node.string("kind") == Some("get") =>
                {
                    Place::Getter
                }
                Kind::MemberExpression => Place::Assignment,
                _ => continue,
            };
            let Some((name, wanted)) = self.wanted_place(node) else { continue };
            let is_right =
                wanted == place && (node.is_true("static") || wanted == Place::Assignment);
            if is_right || !is_in_component(react, node, place) {
                continue;
            }
            let wanted = match wanted {
                Place::Field => "should be declared as a static class property",
                Place::Getter => "should be declared as a static getter class function",
                Place::Assignment => "should be declared outside the class body",
            };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("'{name}' {wanted}.")).with_label(node.span()),
            );
        }
    }
}

impl StaticPropertyPlacement {
    /// Name of the property, and where the options want it.
    fn wanted_place(&self, node: Node) -> Option<(&'static str, Place)> {
        let Config(default, places) = &*self.0;
        let (name, place) = if node.is_prop_types_declaration() {
            ("propTypes", places.prop_types)
        } else if node.is_default_props_declaration() {
            ("defaultProps", places.default_props)
        } else if node.key_name() == Some("childContextTypes") {
            ("childContextTypes", places.child_context_types)
        } else if node.is_context_types_declaration() {
            ("contextTypes", places.context_types)
        } else if node.key_name() == Some("contextType") {
            ("contextType", places.context_type)
        } else if node.property_name_node().is_some_and(Node::is_display_name_declaration) {
            ("displayName", places.display_name)
        } else {
            return None;
        };
        Some((name, place.unwrap_or(*default)))
    }
}

/// Whether the property belongs to a class component.
fn is_in_component<'c, 'a>(react: React<'c, 'a>, node: Node<'c, 'a>, place: Place) -> bool {
    if place != Place::Assignment {
        return react.parent_es6_component(node).is_some();
    }
    node.parent().is_some_and(|parent| parent.get("right").is_some())
        && !react
            .scopes_around(node)
            .any(|scope| react.block(scope).is_some_and(|block| block.is(Kind::ClassDeclaration)))
        && react.related_component(node).is_some_and(|component| react.is_es6_component(component))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StaticPropertyPlacement>();
}
