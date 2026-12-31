use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_urls::{is_subresource_position, is_trustworthy_local_url},
        js_text::{js_text, literal_value},
    },
    rule::Rule,
};

const MESSAGE: &str = "🔒 CWE-311 OWASP:A04-Cryptographic CVSS:7.5 | Detect HTTP resources in HTTPS pages detected - Literal containing http:// in HTTPS context | MEDIUM\n   Fix: Review and apply secure practices | https://cwe.mitre.org/data/definitions/311.html";

#[derive(Debug, Default, Clone)]
pub struct DetectMixedContent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `http://` URLs for things the page loads, such as images, scripts and frames.
    ///
    /// ### Why is this bad?
    ///
    /// An HTTPS page that loads over HTTP lets the network change what the page shows or runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <script src="http://cdn.acme.io/app.js" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <script src="https://cdn.acme.io/app.js" />;
    /// ```
    DetectMixedContent,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Disallow loading resources over HTTP.",
);

impl Rule for DetectMixedContent {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let report = |span: Span| ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(span));
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::TemplateLiteral(template) => {
                    let Some(cooked) = template.quasis.first().and_then(|quasi| quasi.value.cooked)
                    else {
                        continue;
                    };
                    let cooked = js_text(cooked);
                    if is_cleartext(&cooked)
                        && !is_trustworthy_local_url(&cooked)
                        && is_subresource_position(node.id(), ctx)
                    {
                        report(template.span);
                    }
                }
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    if is_cleartext(&value)
                        && is_subresource_position(node.id(), ctx)
                        && !is_trustworthy_local_url(&value)
                    {
                        report(literal.span);
                    }
                }
                _ => {}
            }
        }
    }
}

/// `/^http:\/\//i`
fn is_cleartext(value: &str) -> bool {
    value.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://"))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DetectMixedContent>();
}
