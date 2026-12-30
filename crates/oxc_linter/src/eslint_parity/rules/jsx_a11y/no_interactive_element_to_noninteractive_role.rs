use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, Value, attribute_name, is_dom_element, is_interactive_element,
        is_non_interactive_role, is_presentation_role, parent_element_type,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoInteractiveElementToNoninteractiveRole(Box<Config>);

/// For each element the roles that it may take anyway.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
pub struct Config(FxHashMap<String, Vec<String>>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a role that is not interactive on an interactive element.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers then hide that the element can be used.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <button role="article" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div role="article" />
    /// ```
    NoInteractiveElementToNoninteractiveRole,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow non-interactive roles on interactive elements.",
);

impl Rule for NoInteractiveElementToNoninteractiveRole {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        if attribute_name(&attribute.name) != "role" {
            return;
        }
        let AstKind::JSXOpeningElement(element) = ctx.nodes().parent_kind(node.id()) else {
            return;
        };
        let Some(element_type) = parent_element_type(node, ctx).filter(|name| is_dom_element(name))
        else {
            return;
        };
        let attributes = Attributes::new(&element.attributes, ctx);
        if let Some(allowed) = self.0.0.get(&element_type)
            && matches!(attributes.literal("role"), Value::String(role) if allowed.contains(&role))
        {
            return;
        }
        if is_interactive_element(&element_type, attributes)
            && (is_non_interactive_role(&element_type, attributes)
                || is_presentation_role(attributes))
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Interactive elements should not be assigned non-interactive roles.",
                )
                .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInteractiveElementToNoninteractiveRole>();
}
