use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node},
        react_presence::may_have_elements,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `children` as a prop.
    ///
    /// With the option `allowFunctions`, a function has to be in the prop, and may not stand between the tags.
    ///
    /// ### Why is this bad?
    ///
    /// Children between the tags show the structure of the page. `createElement` takes them as arguments after the props.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// const element = <div children="Children" />;
    /// const call = React.createElement("div", { children: "Children" });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// const element = <div>Children</div>;
    /// const call = React.createElement("div", {}, "Children");
    /// ```
    NoChildrenProp,
    react,
    correctness,
    config = NoChildrenProp,
    version = "1.100.0",
    short_description = "Disallow `children` as a prop.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoChildrenProp {
    /// Whether functions go into the prop, and not between the tags.
    allow_functions: bool,
}

impl Rule for NoChildrenProp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_have_elements(ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::JSXAttribute, Kind::JSXElement, Kind::CallExpression]) {
            let message = match node.kind() {
                Kind::JSXAttribute => self.check_attribute(node),
                Kind::JSXElement => self.check_element(node),
                Kind::CallExpression if react.is_create_element(node) => self.check_call(node),
                _ => None,
            };
            if let Some(message) = message {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(node.span()));
            }
        }
    }
}

impl NoChildrenProp {
    /// Whether the node is a function that the option sends into the prop.
    fn is_function(&self, node: Node) -> bool {
        self.allow_functions && node.kind().is_function_like_expression()
    }

    /// The function in `{() => {}}`, if this is one.
    fn has_function(&self, container: Node) -> bool {
        container.is(Kind::JSXExpressionContainer)
            && container.get("expression").is_some_and(|expression| self.is_function(expression))
    }

    /// Checks `children="a"`.
    fn check_attribute(&self, attribute: Node) -> Option<&'static str> {
        let is_children = attribute.get("name").and_then(Node::name) == Some("children");
        let is_function = attribute.get("value").is_some_and(|value| self.has_function(value));
        (is_children && !is_function).then_some("Do not pass children as props. Instead, nest children between the opening and closing tags.")
    }

    /// Checks `<A>{() => {}}</A>`.
    fn check_element(&self, element: Node) -> Option<&'static str> {
        let mut children = element.nodes("children");
        let is_function = children.next().is_some_and(|child| self.has_function(child));
        (is_function && children.next().is_none()).then_some("Do not nest a function between the opening and closing tags. Instead, pass it as a prop.")
    }

    /// Checks `React.createElement("a", { children: "b" })`.
    fn check_call(&self, call: Node) -> Option<&'static str> {
        let arguments: Vec<Node> = call.nodes("arguments").collect();
        let props = arguments.get(1).filter(|props| props.is(Kind::ObjectExpression))?;
        let children = props
            .nodes("properties")
            .find(|property| property.get("key").and_then(Node::name) == Some("children"));
        if let Some(children) = children {
            let is_function = children.get("value").is_none_or(|value| self.is_function(value));
            return (!is_function).then_some("Do not pass children as props. Instead, pass them as additional arguments to React.createElement.");
        }
        let is_function = arguments.len() == 3 && self.is_function(arguments[2]);
        is_function.then_some("Do not pass a function as an additional argument to React.createElement. Instead, pass it as a prop.")
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoChildrenProp>();
}
