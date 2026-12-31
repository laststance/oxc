use cow_utils::CowUtils;
use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, NoOptions, aria_property, attribute_name, element_type, is_reserved_element,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AriaUnsupportedElements;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `role` and `aria-*` on elements that take none, such as `<meta>`.
    ///
    /// ### Why is this bad?
    ///
    /// These elements are not shown, so the attributes reach nobody.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <meta aria-hidden="false" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <meta charSet="UTF-8" />
    /// ```
    AriaUnsupportedElements,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Disallow ARIA on elements that take none.",
);

impl Rule for AriaUnsupportedElements {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if !element_type(element, ctx).is_some_and(|name| is_reserved_element(&name)) {
            return;
        }
        for attribute in Attributes::new(&element.attributes, ctx).written() {
            let name = attribute_name(&attribute.name).cow_to_lowercase().into_owned();
            if name == "role" || aria_property(&name).is_some() {
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "This element does not support ARIA roles, states and properties. Try removing the prop '{name}'."
                    ))
                    .with_label(element.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AriaUnsupportedElements>();
}
