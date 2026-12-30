use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{
        attribute_string, attribute_value_span, dom_element_type, find_attribute,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoMissingIframeSandbox;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `sandbox` attribute on every `iframe`.
    ///
    /// ### Why is this bad?
    ///
    /// Without a sandbox the framed page can run scripts and navigate the parent.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <iframe src="https://example.com" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <iframe src="https://example.com" sandbox="allow-scripts" />
    /// ```
    DomNoMissingIframeSandbox,
    eslint_react,
    suspicious,
    suggestion,
    version = "1.100.0",
    short_description = "Require a `sandbox` on `iframe` elements.",
);

impl Rule for DomNoMissingIframeSandbox {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if dom_element_type(ctx, element) != "iframe" {
            return;
        }
        let opening = &element.opening_element;
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let (span, fix) = match find_attribute(element, "sandbox") {
            None => {
                (opening.span, fixer.insert_text_after_range(opening.name.span(), " sandbox=\"\""))
            }
            Some(sandbox) if attribute_string(ctx, sandbox).is_none() => {
                (attribute_value_span(sandbox), fixer.replace(sandbox.span, "sandbox=\"\""))
            }
            Some(_) => return,
        };
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Missing an explicit sandbox attribute for iframe.")
                .with_label(span),
            [fix.with_message("Add sandbox attribute with value ''.")],
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoMissingIframeSandbox>();
}
