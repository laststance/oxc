use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, NoOptions, Value, element_type, is_focusable},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAriaHiddenOnFocusable;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `aria-hidden="true"` on an element that takes the focus.
    ///
    /// ### Why is this bad?
    ///
    /// A keyboard user can reach an element that a screen reader does not announce.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <button aria-hidden="true" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button aria-hidden="true" tabIndex="-1" />
    /// ```
    NoAriaHiddenOnFocusable,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Disallow `aria-hidden` on focusable elements.",
);

impl Rule for NoAriaHiddenOnFocusable {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        let attributes = Attributes::new(&element.attributes, ctx);
        if attributes.value("aria-hidden") != Value::Bool(true)
            || !element_type(element, ctx).is_some_and(|name| is_focusable(&name, attributes))
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("aria-hidden=\"true\" must not be set on focusable elements.")
                .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAriaHiddenOnFocusable>();
}
