use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, element_type, explicit_role, implicit_role},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoRedundantRoles(Box<Config>);

/// For each element the roles that it may repeat, `{ "nav": ["navigation"] }` by default.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
pub struct Config(FxHashMap<String, Vec<String>>);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `role` that the element already has.
    ///
    /// ### Why is this bad?
    ///
    /// The attribute says nothing new, and it goes stale when the element changes.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <button role="button" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button />
    /// ```
    NoRedundantRoles,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow redundant roles.",
);

impl Rule for NoRedundantRoles {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        let Some(explicit) = explicit_role(attributes) else { return };
        let Some(element_type) = element_type(element, ctx) else { return };
        if implicit_role(&element_type, attributes) != Some(explicit.name) {
            return;
        }
        let is_allowed = match self.0.0.get(&element_type) {
            Some(roles) => roles.iter().any(|role| role == explicit.name),
            // Only `navigation` is what `nav` implies
            None => element_type == "nav",
        };
        if !is_allowed {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "The element {element_type} has an implicit role of {}. Defining this explicitly is redundant and should be avoided.",
                    explicit.name
                ))
                .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoRedundantRoles>();
}
