use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{NodeValue, element_name, node_value},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct GoogleFontPreconnect;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `rel="preconnect"` on a link to `fonts.gstatic.com`.
    ///
    /// ### Why is this bad?
    ///
    /// Without it, the browser connects late and the font loads late.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <link href="https://fonts.gstatic.com" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <link rel="preconnect" href="https://fonts.gstatic.com" />
    /// ```
    GoogleFontPreconnect,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Ensure `preconnect` is used with Google Fonts.",
);

impl Rule for GoogleFontPreconnect {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("link") {
            return;
        }
        let NodeValue::Text(href) = node_value(element, "href", ctx) else { return };
        if !href.starts_with("https://fonts.gstatic.com")
            || matches!(node_value(element, "rel", ctx), NodeValue::Text(rel) if rel == "preconnect")
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "`rel=\"preconnect\"` is missing from Google Font. See: https://nextjs.org/docs/messages/google-font-preconnect",
            )
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GoogleFontPreconnect>();
}
