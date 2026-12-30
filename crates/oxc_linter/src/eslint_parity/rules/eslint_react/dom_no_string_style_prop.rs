use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{
        attribute_string, attribute_value_span, find_attribute, is_host_element,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoStringStyleProp;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a string as the `style` prop of a DOM element.
    ///
    /// ### Why is this bad?
    ///
    /// React throws, since `style` takes an object.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div style="color: red" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div style={{ color: "red" }} />
    /// ```
    DomNoStringStyleProp,
    eslint_react,
    correctness,
    version = "1.100.0",
    short_description = "Disallow a string `style` prop.",
);

impl Rule for DomNoStringStyleProp {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if !is_host_element(element) {
            return;
        }
        let Some(style) = find_attribute(element, "style") else { return };
        if attribute_string(ctx, style).is_some() {
            ctx.diagnostic(
                OxcDiagnostic::warn("Do not use string style prop. Use an object instead.")
                    .with_label(attribute_value_span(style)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoStringStyleProp>();
}
