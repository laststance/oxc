use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, React},
    rule::{DefaultRuleConfig, Rule},
    utils::AlwaysNever,
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct StateInConstructor(AlwaysNever);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one place for the first state of a class component: the constructor or a class field.
    ///
    /// `"always"` is the default and asks for the constructor. `"never"` asks for a class field.
    ///
    /// ### Why is this bad?
    ///
    /// Two places in one code base make it harder to find the state of a component.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   state = { bar: 0 };
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Foo extends React.Component {
    ///   constructor(props) {
    ///     super(props);
    ///     this.state = { bar: 0 };
    ///   }
    /// }
    /// ```
    StateInConstructor,
    react,
    style,
    config = AlwaysNever,
    version = "1.100.0",
    short_description = "Require one place for the first state of a class component.",
);

impl Rule for StateInConstructor {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let react = ctx.react();
        for node in react.nodes_of([Kind::PropertyDefinition, Kind::AssignmentExpression]) {
            let message = match (&self.0, node.kind()) {
                (AlwaysNever::Always, Kind::PropertyDefinition)
                    if !node.is_true("static")
                        && node.get("key").and_then(Node::name) == Some("state") =>
                {
                    "State initialization should be in a constructor"
                }
                (AlwaysNever::Never, Kind::AssignmentExpression)
                    if node.get("left").is_some_and(Node::is_state_member)
                        && is_in_constructor(react, node) =>
                {
                    "State initialization should be in a class property"
                }
                _ => continue,
            };
            if react.parent_es6_component(node).is_some() {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
            }
        }
    }
}

/// `astUtil.inConstructor`. A function inside of the constructor counts too.
fn is_in_constructor(react: React, node: Node) -> bool {
    react
        .scopes_around(node)
        .filter_map(|scope| react.block(scope)?.parent())
        .any(|owner| owner.string("kind") == Some("constructor"))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<StateInConstructor>();
}
