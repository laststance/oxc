use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, Value, element_type, is_dom_element, is_hidden_from_screen_reader,
        is_interactive_element, is_interactive_role, may_have_accessible_label,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct ControlHasAssociatedLabel(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Attributes that label a control besides `alt`, `aria-label` and `aria-labelledby`.
    label_attributes: Vec<String>,
    /// Components to check like a control, as glob patterns where they are children.
    control_components: Vec<String>,
    /// Elements to leave alone besides `link`.
    ignore_elements: Vec<String>,
    /// Roles to leave alone.
    ignore_roles: Vec<String>,
    /// How many levels of children can hold the label, 2 by default and 25 at most.
    depth: Option<u64>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a text label on a control such as a button.
    ///
    /// ### Why is this bad?
    ///
    /// A screen reader cannot say what an unlabelled control does.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <button />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button>Save</button>
    /// ```
    ControlHasAssociatedLabel,
    jsx_a11y,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require labels on controls.",
);

impl Rule for ControlHasAssociatedLabel {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(control) = node.kind() else { return };
        let element = &control.opening_element;
        let attributes = Attributes::new(&element.attributes, ctx);
        let tag = element_type(element, ctx);
        let tag = tag.as_deref();
        let is_listed = |list: &[String]| tag.is_some_and(|tag| list.iter().any(|one| one == tag));
        // `link` can get its label from where it cannot be seen
        if tag == Some("link") || is_listed(&self.0.ignore_elements) {
            return;
        }
        if matches!(attributes.literal("role"), Value::String(role)
            if self.0.ignore_roles.contains(&role))
        {
            return;
        }
        let tag_name = tag.unwrap_or_default();
        if is_hidden_from_screen_reader(tag_name, &element.attributes, ctx) {
            return;
        }
        let needs_label = is_interactive_element(tag_name, attributes)
            || (is_dom_element(tag_name) && is_interactive_role(attributes))
            || is_listed(&self.0.control_components);
        if !needs_label {
            return;
        }
        let depth = self.0.depth.unwrap_or(2).min(25);
        if !may_have_accessible_label(
            control,
            depth,
            &self.0.label_attributes,
            &self.0.control_components,
            ctx,
        ) {
            ctx.diagnostic(
                OxcDiagnostic::warn("A control must be associated with a text label.")
                    .with_label(element.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ControlHasAssociatedLabel>();
}
