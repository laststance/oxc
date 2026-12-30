use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::eslint_react_dom::{
            attribute_string, attribute_value_span, dom_element_type, find_attribute,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoUnsafeIframeSandbox;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `sandbox` that allows both scripts and the same origin.
    ///
    /// ### Why is this bad?
    ///
    /// A framed page with both can remove its own sandbox.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <iframe sandbox="allow-scripts allow-same-origin" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <iframe sandbox="allow-scripts" />
    /// ```
    DomNoUnsafeIframeSandbox,
    eslint_react,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow unsafe `iframe` sandbox values.",
);

impl Rule for DomNoUnsafeIframeSandbox {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if dom_element_type(ctx, element) != "iframe" {
            return;
        }
        let Some(sandbox) = find_attribute(element, "sandbox") else { return };
        let Some(value) = attribute_string(ctx, sandbox) else { return };
        let allows = |token: &str| value.split(is_whitespace).any(|found| found == token);
        if allows("allow-scripts") && allows("allow-same-origin") {
            ctx.diagnostic(
                OxcDiagnostic::warn("Unsafe 'sandbox' attribute value on 'iframe' component.")
                    .with_label(attribute_value_span(sandbox)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoUnsafeIframeSandbox>();
}
