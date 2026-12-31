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
pub struct NoWorkerMessageInnerhtml(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows putting the data of a Web Worker message into the page as HTML.
    ///
    /// ### Why is this bad?
    ///
    /// The worker may pass on untrusted input, which then runs as script on the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const worker = new Worker("worker.js");
    /// worker.onmessage = (event) => {
    ///   output.innerHTML = event.data;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const worker = new Worker("worker.js");
    /// worker.onmessage = (event) => {
    ///   output.textContent = event.data;
    /// };
    /// ```
    NoWorkerMessageInnerhtml,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow Web Worker data in `innerHTML` and other HTML sinks.",
);

impl Rule for NoWorkerMessageInnerhtml {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        report_message_sinks(
            PayloadSource::Worker,
            |_| true,
            |sink| {
                format!(
                    "🔒 CWE-79 OWASP:A03-Injection CVSS:7.5 | Using {sink} with Worker message data can enable XSS if the worker processes untrusted input. | HIGH [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Sanitize worker data with DOMPurify before rendering, or use textContent. | https://developer.mozilla.org/en-US/docs/Web/API/Worker/message_event"
                )
            },
            ctx,
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWorkerMessageInnerhtml>();
}
