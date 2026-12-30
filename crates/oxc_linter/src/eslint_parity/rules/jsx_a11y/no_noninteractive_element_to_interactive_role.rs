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
        Attributes, attribute_name, explicit_role, is_dom_element, is_interactive_role,
        is_non_interactive_element, parent_element_type,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoNoninteractiveElementToInteractiveRole(Box<Config>);

/// For each element the roles that it may take anyway.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
pub struct Config(FxHashMap<String, Vec<String>>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an interactive role on an element that is not interactive.
    ///
    /// ### Why is this bad?
    ///
    /// The element does not behave like the role that screen readers announce.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <h1 role="button" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div role="button" />
    /// ```
    NoNoninteractiveElementToInteractiveRole,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow interactive roles on non-interactive elements.",
);

impl Rule for NoNoninteractiveElementToInteractiveRole {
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
            && explicit_role(attributes)
                .is_some_and(|role| allowed.iter().any(|one| one == role.name))
        {
            return;
        }
        if is_non_interactive_element(&element_type, attributes) && is_interactive_role(attributes)
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Non-interactive elements should not be assigned interactive roles.",
                )
                .with_label(attribute.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNoninteractiveElementToInteractiveRole>();
}
