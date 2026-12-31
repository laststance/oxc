use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{
        NoOptions, aria_property, attribute_name, suggest_aria_properties,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct AriaProps;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `aria-*` attributes that ARIA does not define.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers ignore them, so a typo loses the information.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <div aria-labeledby="a" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <div aria-labelledby="a" />
    /// ```
    AriaProps,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Disallow unknown `aria-*` attributes.",
);

impl Rule for AriaProps {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXAttribute(attribute) = node.kind() else { return };
        let name = attribute_name(&attribute.name);
        if !name.starts_with("aria-") || aria_property(&name).is_some() {
            return;
        }
        let suggestions = suggest_aria_properties(&name);
        let mut message = format!("{name}: This attribute is an invalid ARIA attribute.");
        if !suggestions.is_empty() {
            message = format!("{message} Did you mean to use {}?", suggestions.join(","));
        }
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(attribute.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<AriaProps>();
}
