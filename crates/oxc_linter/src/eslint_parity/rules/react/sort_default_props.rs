use cow_utils::CowUtils;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node, compare_utf16},
        react_presence::may_name,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `defaultProps` in alphabetical order.
    ///
    /// The option `ignoreCase` compares without case.
    ///
    /// ### Why is this bad?
    ///
    /// A sorted list makes it easier to find a prop and to see that one is missing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.a}</div>;
    /// }
    /// Component.defaultProps = { b: "", a: "" };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// function Component(props) {
    ///   return <div>{props.a}</div>;
    /// }
    /// Component.defaultProps = { a: "", b: "" };
    /// ```
    SortDefaultProps,
    react,
    style,
    config = SortDefaultProps,
    version = "1.100.0",
    short_description = "Require `defaultProps` in alphabetical order.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SortDefaultProps {
    /// Whether to compare without case.
    ignore_case: bool,
}

impl Rule for SortDefaultProps {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_name("defaultProps", ctx) && !may_name("getDefaultProps", ctx) {
            return;
        }
        let react = ctx.react();
        for node in react.nodes_of([Kind::PropertyDefinition, Kind::MemberExpression]) {
            let value = match node.kind() {
                Kind::PropertyDefinition => node.get("value"),
                Kind::MemberExpression => node.parent().and_then(|parent| parent.get("right")),
                _ => continue,
            };
            let Some(value) = value.filter(|_| node.is_default_props_declaration()) else {
                continue;
            };
            let object = match value.kind() {
                Kind::ObjectExpression => Some(value),
                Kind::Identifier => value.name().and_then(|name| react.variable_value(value, name)),
                _ => None,
            };
            if let Some(object) = object {
                self.check(object, ctx);
            }
        }
    }
}

impl SortDefaultProps {
    fn check(&self, object: Node, ctx: &LintContext) {
        let name = |property: Node| {
            let key = property.get("key").or_else(|| property.get("argument"));
            let name = key.map_or("", Node::text);
            if self.ignore_case { name.cow_to_lowercase().into_owned() } else { name.to_string() }
        };
        let mut previous: Option<Node> = None;
        for property in object.nodes("properties") {
            // Each part between two spreads has an order of its own
            if property.is(Kind::SpreadElement) {
                previous = None;
                continue;
            }
            if let Some(previous) = previous
                && compare_utf16(&name(property), &name(previous)).is_lt()
            {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Default prop types declarations should be sorted alphabetically",
                    )
                    .with_label(property.span()),
                );
                continue;
            }
            previous = Some(property);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SortDefaultProps>();
}
