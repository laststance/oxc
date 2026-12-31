use serde::Deserialize;

use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{SkipTests, is_test_file},
        browser_security_sinks::{PayloadSource, report_message_sinks},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoWebsocketInnerhtml(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows putting the data of a WebSocket message into the page as HTML.
    ///
    /// ### Why is this bad?
    ///
    /// A hostile server, or someone on the wire, can send markup that runs script.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const socket = new WebSocket(url);
    /// socket.onmessage = (event) => {
    ///   output.innerHTML = event.data;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const socket = new WebSocket(url);
    /// socket.onmessage = (event) => {
    ///   output.textContent = event.data;
    /// };
    /// ```
    NoWebsocketInnerhtml,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow WebSocket data in `innerHTML` and other HTML sinks.",
);

impl Rule for NoWebsocketInnerhtml {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        report_message_sinks(
            PayloadSource::WebSocket,
            |_| true,
            |sink| {
                format!(
                    "🔒 CWE-79 OWASP:A03-Injection CVSS:8.1 | Using {sink} with WebSocket data enables XSS attacks. Malicious server or MITM can send crafted HTML to execute scripts. | HIGH [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Use textContent for plain text, or sanitize with DOMPurify before using innerHTML. | https://developer.mozilla.org/en-US/docs/Web/API/WebSocket"
                )
            },
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWebsocketInnerhtml>();
}
