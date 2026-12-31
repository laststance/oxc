use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        Attributes, NoOptions, Value, element_type, is_dom_element, is_interactive_element,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AriaActivedescendantHasTabindex;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an element with `aria-activedescendant` to take the focus.
    ///
    /// ### Why is this bad?
    ///
    /// The attribute manages the focus inside the element, which needs the focus first.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div aria-activedescendant={id} />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div aria-activedescendant={id} tabIndex={0} />
    /// ```
    AriaActivedescendantHasTabindex,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Require focus on elements with `aria-activedescendant`.",
);

impl Rule for AriaActivedescendantHasTabindex {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        if attributes.get("aria-activedescendant").is_none() {
            return;
        }
        let Some(element_type) = element_type(element, ctx) else { return };
        if !is_dom_element(&element_type) {
            return;
        }
        let tab_index = attributes.tab_index();
        if (tab_index == Value::Undefined && is_interactive_element(&element_type, attributes))
            || tab_index.number() >= -1.0
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "An element that manages focus with `aria-activedescendant` must have a tabindex",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AriaActivedescendantHasTabindex>();
}
