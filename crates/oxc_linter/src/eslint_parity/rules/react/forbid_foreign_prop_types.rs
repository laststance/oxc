use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        react::{Kind, Node},
        react_presence::may_have_string,
    },
    rule::{DefaultRuleConfig, Rule},
};

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows reading the `propTypes` of another component.
    ///
    /// The option `allowInPropTypes` allows it inside of other `propTypes`.
    ///
    /// ### Why is this bad?
    ///
    /// Some build tools remove `propTypes` from production code. Code that reads them breaks there.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// import SomeComponent from "./SomeComponent";
    /// SomeComponent.propTypes;
    ///
    /// const { propTypes } = SomeComponent;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// import SomeComponent, { propTypes as someComponentPropTypes } from "./SomeComponent";
    /// ```
    ForbidForeignPropTypes,
    react,
    restriction,
    config = ForbidForeignPropTypes,
    version = "1.100.0",
    short_description = "Disallow reading the `propTypes` of another component.",
);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct ForbidForeignPropTypes {
    /// Whether other `propTypes` may read them.
    allow_in_prop_types: bool,
}

impl Rule for ForbidForeignPropTypes {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        DefaultRuleConfig::<Self>::from_value(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        if !may_have_string("propTypes", ctx) {
            return;
        }
        for node in ctx.react().nodes_of([Kind::MemberExpression, Kind::ObjectPattern]) {
            let found = match node.kind() {
                Kind::MemberExpression => node.get("property").filter(|property| {
                    let is_prop_types = match property.kind() {
                        Kind::Identifier => {
                            !node.is_true("computed") && property.name() == Some("propTypes")
                        }
                        Kind::Literal => property.value().as_str() == Some("propTypes"),
                        _ => false,
                    };
                    is_prop_types
                        && !node.is_assignment_target()
                        && !(self.allow_in_prop_types && is_in_prop_types(node))
                }),
                Kind::ObjectPattern => node.nodes("properties").find(|property| {
                    property.is(Kind::Property)
                        && property.get("key").and_then(Node::name) == Some("propTypes")
                }),
                _ => None,
            };
            if let Some(found) = found {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Using propTypes from another component is not safe because they may be removed in production builds")
                        .with_label(found.span()),
                );
            }
        }
    }
}

/// `isAllowedAssignment`: whether the closest assignment or class field sets `propTypes`.
fn is_in_prop_types(node: Node) -> bool {
    let assignment = node.ancestors().find(|node| node.is(Kind::AssignmentExpression));
    let field = node.ancestors().find(|node| node.is(Kind::PropertyDefinition));
    assignment.and_then(|it| it.get("left")).and_then(Node::property_name) == Some("propTypes")
        || field.and_then(|field| field.get("key")).and_then(Node::name) == Some("propTypes")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForbidForeignPropTypes>();
}
