use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Prop, Value, attribute_name, is_dom_element, literal_prop_value, parent_element_type, role,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct AriaRole(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Roles to allow besides the ones of ARIA.
    allowed_invalid_roles: Vec<String>,
    /// Only checks HTML elements, and no components.
    #[serde(rename = "ignoreNonDOM")]
    ignore_non_dom: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `role` to hold roles of ARIA that are not abstract.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers ignore other roles, so the element keeps no meaning.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div role="datepicker" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div role="button" />
    /// ```
    AriaRole,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce valid ARIA roles.",
);

impl Rule for AriaRole {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        if attribute_name(&attribute.name).cow_to_uppercase() != "ROLE"
            || (self.0.ignore_non_dom
                && !parent_element_type(node, ctx).is_some_and(|name| is_dom_element(&name)))
        {
            return;
        }
        // Without a value the role is dropped, and `null` is what is not written out
        let value = literal_prop_value(&Prop::Attribute(attribute), ctx);
        if matches!(value, Value::Undefined | Value::Null) {
            return;
        }
        let is_valid = value.text().split(' ').all(|name| {
            self.0.allowed_invalid_roles.iter().any(|allowed| allowed == name)
                || role(name).is_some_and(|role| !role.is_abstract)
        });
        if !is_valid {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Elements with ARIA roles must use a valid, non-abstract ARIA role.",
                )
                .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AriaRole>();
}
