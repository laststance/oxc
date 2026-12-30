use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom::{dom_element_type, find_attribute},
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DomNoMissingButtonType;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `type` attribute on every `button`.
    ///
    /// ### Why is this bad?
    ///
    /// A button without a type submits the form around it, which is often a surprise.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <button>Open</button>
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button type="button">Open</button>
    /// ```
    DomNoMissingButtonType,
    eslint_react,
    restriction,
    suggestion,
    version = "1.100.0",
    short_description = "Require a `type` on `button` elements.",
);

impl Rule for DomNoMissingButtonType {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXElement(element) = node.kind() else { return };
        if dom_element_type(ctx, element) != "button" || find_attribute(element, "type").is_some() {
            return;
        }
        let opening = &element.opening_element;
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        let suggestions = ["button", "submit", "reset"].map(|kind| {
            fixer
                .insert_text_after_range(opening.name.span(), format!(" type=\"{kind}\""))
                .with_message(format!("Add type attribute with value '{kind}'."))
        });
        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn("Missing an explicit type attribute for button.")
                .with_label(opening.span),
            suggestions,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DomNoMissingButtonType>();
}
