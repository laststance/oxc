use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, NoOptions, Prop, Value, aria_property, attribute_name, element_type,
        implicit_role, literal_prop_value, prop_value, role,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RoleSupportsAriaProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `aria-*` attributes that the role of an element does not support.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers ignore them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div role="link" aria-checked />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div role="checkbox" aria-checked />
    /// ```
    RoleSupportsAriaProps,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Enforce the ARIA attributes that a role supports.",
);

impl Rule for RoleSupportsAriaProps {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        // Only an element with an `aria-*` attribute can be reported
        if !attributes
            .written()
            .any(|attribute| attribute_name(&attribute.name).starts_with("aria-"))
        {
            return;
        }
        let element_type = element_type(element, ctx);
        let explicit = attributes.get("role");
        let is_implicit = explicit.is_none();
        let name = match explicit {
            Some(prop) => match literal_prop_value(&prop, ctx) {
                Value::String(name) => name,
                _ => return,
            },
            None => {
                match element_type.as_deref().and_then(|name| implicit_role(name, attributes)) {
                    Some(name) => name.to_string(),
                    None => return,
                }
            }
        };
        let Some(role) = role(&name) else { return };
        for attribute in attributes.written() {
            let prop = attribute_name(&attribute.name);
            if aria_property(&prop).is_none()
                || role.props.contains(&prop.as_ref())
                || matches!(
                    prop_value(&Prop::Attribute(attribute), ctx),
                    Value::Null | Value::Undefined
                )
            {
                continue;
            }
            let mut message = format!("The attribute {prop} is not supported by the role {name}.");
            if is_implicit {
                let tag = element_type.as_deref().unwrap_or_default();
                message = format!("{message} This role is implicit on the element {tag}.");
            }
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RoleSupportsAriaProps>();
}
