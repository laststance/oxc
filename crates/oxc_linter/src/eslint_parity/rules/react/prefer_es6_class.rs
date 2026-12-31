use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::Kind,
    rule::{DefaultRuleConfig, Rule},
    utils::AlwaysNever,
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferEs6Class(AlwaysNever);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires one way to write class components: `class` or `createReactClass`.
    ///
    /// `"always"` is the default and asks for `class`. `"never"` asks for `createReactClass`.
    ///
    /// ### Why is this bad?
    ///
    /// Two styles in one code base make components harder to read and to move around.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// var Hello = createReactClass({
    ///   render: function () {
    ///     return <div>Hello {this.props.name}</div>;
    ///   },
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>Hello {this.props.name}</div>;
    ///   }
    /// }
    /// ```
    PreferEs6Class,
    react,
    style,
    config = AlwaysNever,
    version = "1.100.0",
    short_description = "Require either `class` or `createReactClass` for components.",
);

impl Rule for PreferEs6Class {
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
        for node in react.nodes_of([Kind::ObjectExpression, Kind::ClassDeclaration]) {
            let message = match (&self.0, node.kind()) {
                (AlwaysNever::Always, Kind::ObjectExpression) if react.is_es5_component(node) => {
                    "Component should use es6 class instead of createClass"
                }
                (AlwaysNever::Never, Kind::ClassDeclaration) if react.is_es6_component(node) => {
                    "Component should use createClass instead of es6 class"
                }
                _ => continue,
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferEs6Class>();
}
