use oxc_ast::{
    AstKind,
    ast::{Expression, ObjectPropertyKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::nextjs::{NodeValue, element_name, node_value},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NextScriptForGa;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Finds Google Analytics and Tag Manager loaded with a `<script>` tag.
    ///
    /// ### Why is this bad?
    ///
    /// The components of `@next/third-parties/google` load them without slowing the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <script src="https://www.googletagmanager.com/gtag/js?id=G-1" />
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <GoogleAnalytics gaId="G-1" />
    /// ```
    NextScriptForGa,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Prefer `@next/third-parties/google` over inline scripts.",
);

const ANALYTICS: &str = "Prefer `GoogleAnalytics` component from `@next/third-parties/google` when using the inline script for Google Analytics. See: https://nextjs.org/docs/messages/next-script-for-ga";
const TAG_MANAGER: &str = "Prefer `GoogleTagManager` component from `@next/third-parties/google` when using the inline script for Google Tag Manager. See: https://nextjs.org/docs/messages/next-script-for-ga";

impl Rule for NextScriptForGa {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::JSXOpeningElement(element) = node.kind() else { return };
        if element_name(&element.name) != Some("script") {
            return;
        }
        let report = |message: &'static str| {
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(element.span));
        };
        if let NodeValue::Text(source) = node_value(element, "src", ctx) {
            if source.contains("www.google-analytics.com/analytics.js") {
                return report(ANALYTICS);
            }
            if source.contains("www.googletagmanager.com/gtag/js") {
                return report(TAG_MANAGER);
            }
        }
        // The script in `dangerouslySetInnerHTML={{ __html: `...` }}`, whatever the key is
        let NodeValue::Object(object) = node_value(element, "dangerouslySetInnerHTML", ctx) else {
            return;
        };
        let Some(ObjectPropertyKind::ObjectProperty(property)) = object.properties.first() else {
            return;
        };
        let Expression::TemplateLiteral(template) = property.value.without_parentheses() else {
            return;
        };
        let Some(html) = template.quasis.first().map(|quasi| quasi.value.raw.as_str()) else {
            return;
        };
        if html.contains("www.google-analytics.com/analytics.js") {
            report(ANALYTICS);
        } else if html.contains("www.googletagmanager.com/gtm.js") {
            report(TAG_MANAGER);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NextScriptForGa>();
}
