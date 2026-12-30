use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_urls::{
            is_non_transmitting_url, is_protocol_inspection, is_websocket_constructor_url,
        },
        js_text::literal_value,
    },
    rule::Rule,
};

const MESSAGE: &str = "🔒 CWE-319 OWASP:A02-Security CVSS:7.5 | Insecure WebSocket connection (ws://) - data transmitted in clear text | HIGH\n   Fix: Use wss:// instead of ws:// for secure WebSocket connections | https://cwe.mitre.org/data/definitions/319.html";

#[derive(Debug, Default, Clone)]
pub struct NoInsecureWebsocket;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `ws://` URLs that are not passed to `new WebSocket` directly.
    ///
    /// ### Why is this bad?
    ///
    /// Anyone on the network can read and change what travels over `ws://`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const url = "ws://chat.acme.io";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const url = "wss://chat.acme.io";
    /// ```
    NoInsecureWebsocket,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `ws://` URLs.",
);

impl Rule for NoInsecureWebsocket {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let report = |span: Span| ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(span));
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    if is_cleartext(&value)
                        && !is_protocol_inspection(node.id(), true, ctx)
                        && !is_non_transmitting_url(&value)
                        // `require-websocket-wss` owns the constructor's URL
                        && !is_websocket_constructor_url(node.id(), ctx)
                    {
                        report(literal.span);
                    }
                }
                AstKind::TemplateLiteral(template) => {
                    let Some(first) = template.quasis.first() else { continue };
                    let first = first.value.raw.as_str();
                    if !is_cleartext(first) {
                        continue;
                    }
                    let authority = first[5..].split(['/', '?', '#']).next().unwrap_or_default();
                    let authority = authority.strip_suffix(':').unwrap_or(authority);
                    if !is_non_transmitting_url(&format!("ws://{authority}"))
                        && !is_protocol_inspection(node.id(), true, ctx)
                        && !is_websocket_constructor_url(node.id(), ctx)
                    {
                        report(template.span);
                    }
                }
                _ => {}
            }
        }
    }
}

/// `/^ws:\/\//i`
fn is_cleartext(value: &str) -> bool {
    value.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("ws://"))
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInsecureWebsocket>();
}
