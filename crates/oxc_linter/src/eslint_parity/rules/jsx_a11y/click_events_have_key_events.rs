use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, NoOptions, element_type, is_dom_element, is_hidden_from_screen_reader,
        is_interactive_element, is_presentation_role,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ClickEventsHaveKeyEvents;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a key handler next to `onClick` on elements that are not interactive.
    ///
    /// ### Why is this bad?
    ///
    /// Keyboard users cannot click.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div onClick={open} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div onClick={open} onKeyDown={open} />
    /// ```
    ClickEventsHaveKeyEvents,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Require key handlers next to `onClick`.",
);

impl Rule for ClickEventsHaveKeyEvents {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        if attributes.get("onclick").is_none() {
            return;
        }
        let Some(element_type) = element_type(element, ctx) else { return };
        if !is_dom_element(&element_type)
            || is_hidden_from_screen_reader(&element_type, &element.attributes, ctx)
            || is_presentation_role(attributes)
            || is_interactive_element(&element_type, attributes)
            || attributes.has_any(&["onkeydown", "onkeyup", "onkeypress"])
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "Visible, non-interactive elements with click handlers must have at least one keyboard listener.",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ClickEventsHaveKeyEvents>();
}
