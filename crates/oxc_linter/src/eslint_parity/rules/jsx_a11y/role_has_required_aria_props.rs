use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, NoOptions, Prop, Value, attribute_name, is_dom_element,
        is_semantic_role_element, literal_prop_value, parent_element_type, role,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RoleHasRequiredAriaProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the attributes that a role cannot work without.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers cannot say the state of the element without them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <span role="checkbox" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <span role="checkbox" aria-checked="false" />
    /// ```
    RoleHasRequiredAriaProps,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Require the ARIA attributes of a role.",
);

impl Rule for RoleHasRequiredAriaProps {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        if attribute_name(&attribute.name).cow_to_lowercase() != "role" {
            return;
        }
        let AstKind::JSXOpeningElement(element) = ctx.nodes().parent_kind(node.id()) else {
            return;
        };
        let Some(element_type) = parent_element_type(node, ctx).filter(|name| is_dom_element(name))
        else {
            return;
        };
        let value = literal_prop_value(&Prop::Attribute(attribute), ctx);
        if matches!(value, Value::Undefined | Value::Null) {
            return;
        }
        let attributes = Attributes::new(&element.attributes, ctx);
        // Such as `<input type="checkbox" role="switch" />`
        if is_semantic_role_element(&element_type, attributes) {
            return;
        }
        for role in value.text().cow_to_lowercase().split(' ').filter_map(role) {
            let required = role.required_props;
            if !required.iter().all(|prop| attributes.get(prop).is_some()) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "Elements with the ARIA role \"{}\" must have the following attributes defined: {}",
                        role.name,
                        required.join(",")
                    ))
                    .with_label(attribute.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RoleHasRequiredAriaProps>();
}
