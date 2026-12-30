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
pub struct NoPostmessageInnerhtml(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows putting the data of a `postMessage` event into the page as HTML.
    ///
    /// ### Why is this bad?
    ///
    /// Any window can send a message, so it can send markup that runs script.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// window.addEventListener("message", (event) => {
    ///   output.innerHTML = event.data;
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// window.addEventListener("message", (event) => {
    ///   output.textContent = event.data;
    /// });
    /// ```
    NoPostmessageInnerhtml,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow `postMessage` data in `innerHTML` and other HTML sinks.",
);

impl Rule for NoPostmessageInnerhtml {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        report_message_sinks(
            PayloadSource::PostMessage,
            |_| true,
            |sink| {
                format!(
                    "🔒 CWE-79 OWASP:A03-Injection CVSS:8.8 | Using {sink} with postMessage data allows XSS attacks. Any window can send malicious HTML that will be executed. | HIGH [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Use textContent for plain text, or sanitize with DOMPurify before using innerHTML. | https://developer.mozilla.org/en-US/docs/Web/API/Window/postMessage#security_concerns"
                )
            },
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPostmessageInnerhtml>();
}
