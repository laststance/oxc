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
pub struct GoogleFontDisplay;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a good `display` value on a Google Fonts link.
    ///
    /// ### Why is this bad?
    ///
    /// Without it, text stays hidden or moves while the font loads.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <link href="https://fonts.googleapis.com/css?family=Krona+One" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <link href="https://fonts.googleapis.com/css?family=Krona+One&display=optional" />
    /// ```
    GoogleFontDisplay,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Enforce `font-display` for Google Fonts.",
);

impl Rule for GoogleFontDisplay {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("link") {
            return;
        }
        let NodeValue::Text(href) = node_value(element, "href", ctx) else { return };
        if !href.starts_with("https://fonts.googleapis.com/css") {
            return;
        }
        // `split('?', 2)[1]`, which stops at a second `?`
        let query = href.split('?').nth(1).unwrap_or_default();
        let display = url::form_urlencoded::parse(query.as_bytes())
            .find(|(key, _)| key == "display")
            .map(|(_, value)| value);
        let message = match display.as_deref() {
            None => {
                "A font-display parameter is missing (adding `&display=optional` is recommended)."
            }
            Some("auto") => "Auto is not recommended.",
            Some("block") => "Block is not recommended.",
            Some("fallback") => "Fallback is not recommended.",
            Some(_) => return,
        };
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "{message} See: https://nextjs.org/docs/messages/google-font-display"
            ))
            .with_label(element.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GoogleFontDisplay>();
}
