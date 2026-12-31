use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::jsx_a11y::{Attributes, NoOptions, element_type},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct HtmlHasLang;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `lang` on `<html>`.
    ///
    /// ### Why is this bad?
    ///
    /// Screen readers pick how to pronounce a page from it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <html />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <html lang="en" />
    /// ```
    HtmlHasLang,
    jsx_a11y,
    correctness,
    config = NoOptions,
    version = "1.100.0",
    short_description = "Require `lang` on `<html>`.",
);

impl Rule for HtmlHasLang {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        // The original also takes the empty name, which only `settings['jsx-a11y'].components` can give
        if !matches!(element_type(element, ctx).as_deref(), Some("html" | ""))
            || Attributes::new(&element.attributes, ctx).value("lang").is_truthy()
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("<html> elements must have the lang prop.")
                .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<HtmlHasLang>();
}
