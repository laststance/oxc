use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::react::{Kind, Node, RuleComponents},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireOptimization(Box<RequireOptimizationConfig>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `shouldComponentUpdate`, `React.PureComponent` or a mixin with the same effect in class components.
    ///
    /// The option `allowDecorators` lists decorators that do the same.
    ///
    /// ### Why is this bad?
    ///
    /// Without such a check, React renders a component again whenever its parent renders, even if no value changed.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// class Hello extends React.Component {
    ///   render() {
    ///     return <div>Hello {this.props.name}</div>;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// class Hello extends React.PureComponent {
    ///   render() {
    ///     return <div>Hello {this.props.name}</div>;
    ///   }
    /// }
    /// ```
    RequireOptimization,
    react,
    restriction,
    config = RequireOptimizationConfig,
    version = "1.100.0",
    short_description = "Require `shouldComponentUpdate` or the like in class components.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RequireOptimizationConfig {
    /// Names of decorators that already prevent needless updates.
    allow_decorators: Vec<String>,
}

/// Set once the rule found something that prevents needless updates.
#[derive(Default)]
struct IsOptimized(bool);

impl Rule for RequireOptimization {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !ctx.may_have_components() {
            return;
        }
        let react = ctx.react();
        if !react.has_components() {
            return;
        }
        let mut components = RuleComponents::<IsOptimized>::new(react);
        for node in react.nodes_of([
            Kind::ClassDeclaration,
            Kind::FunctionDeclaration,
            Kind::FunctionExpression,
            Kind::ArrowFunctionExpression,
            Kind::MethodDefinition,
            Kind::ObjectExpression,
        ]) {
            let is_optimized = match node.kind() {
                Kind::ClassDeclaration => {
                    node.nodes("decorators").any(|decorator| self.is_optimizing(decorator))
                        || react.is_pure_component(node)
                }
                // The original lets every function pass that is in no class
                kind if kind.is_function_like() => !react.scopes_around(node).any(|scope| {
                    react.block(scope).is_some_and(|block| block.is(Kind::ClassDeclaration))
                }),
                Kind::MethodDefinition => {
                    node.get("key").and_then(Node::name) == Some("shouldComponentUpdate")
                }
                Kind::ObjectExpression => node.nodes("properties").any(|property| {
                    match property.get("key").and_then(Node::name) {
                        Some("shouldComponentUpdate") => true,
                        Some("mixins") => property.get("value").is_some_and(|value| {
                            value
                                .nodes("elements")
                                .any(|element| element.name() == Some("PureRenderMixin"))
                        }),
                        _ => false,
                    }
                }),
                _ => false,
            };
            if is_optimized && let Some(found) = components.set(node, node.enter()) {
                found.0 = true;
            }
        }
        for component in react.components() {
            let component = react.node(component.node);
            if !components.data(component).is_some_and(|found| found.0) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Component is not optimized. Please add a shouldComponentUpdate method.",
                    )
                    .with_label(component.span()),
                );
            }
        }
    }
}

impl RequireOptimization {
    /// Whether this is `@reactMixin.decorate(PureRenderMixin)` or a decorator from the options.
    fn is_optimizing(&self, decorator: Node) -> bool {
        let Some(expression) = decorator.get("expression") else { return false };
        let is_mixin = expression.get("callee").is_some_and(|callee| {
            callee.object_name() == Some("reactMixin") && callee.property_name() == Some("decorate")
        }) && expression
            .nodes("arguments")
            .next()
            .is_some_and(|argument| argument.name() == Some("PureRenderMixin"));
        let is_allowed = expression
            .name()
            .is_some_and(|name| self.0.allow_decorators.iter().any(|allowed| allowed == name));
        is_mixin || is_allowed
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireOptimization>();
}
