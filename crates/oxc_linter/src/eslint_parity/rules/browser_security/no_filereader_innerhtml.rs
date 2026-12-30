use serde::Deserialize;

use oxc_ast::ast::Expression;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, SkipTests, identifier, is_test_file},
        browser_security_sinks::{PayloadSource, report_message_sinks},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoFilereaderInnerhtml(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows putting the content of a file, read with `FileReader`, into the page as HTML.
    ///
    /// ### Why is this bad?
    ///
    /// An uploaded file can carry script, which then runs on the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const reader = new FileReader();
    /// reader.onload = () => {
    ///   preview.innerHTML = reader.result;
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const reader = new FileReader();
    /// reader.onload = () => {
    ///   preview.textContent = reader.result;
    /// };
    /// ```
    NoFilereaderInnerhtml,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow `FileReader` content in `innerHTML` and other HTML sinks.",
);

impl Rule for NoFilereaderInnerhtml {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        report_message_sinks(
            PayloadSource::FileReader,
            reads_file_reader_result,
            |sink| {
                format!(
                    "🔒 CWE-79 OWASP:A03-Injection CVSS:8.1 | Using {sink} with FileReader result enables XSS attacks. Malicious files can contain scripts that execute when rendered. | HIGH [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Sanitize file content with DOMPurify before rendering, or use textContent for plain text. | https://developer.mozilla.org/en-US/docs/Web/API/FileReader"
                )
            },
            ctx,
        );
    }
}

/// Whether the value is `reader.result` or `event.target.result`, with anything read from it.
fn reads_file_reader_result<'a>(expression: &'a Expression<'a>) -> bool {
    let mut current = expression;
    while let Some(member) = Member::of(current) {
        if member.is_named_one_of(&["result"]) {
            return identifier(member.object).is_some()
                || Member::of(member.object).is_some_and(|owner| {
                    owner.is_named_one_of(&["target"]) && identifier(owner.object).is_some()
                });
        }
        current = member.object;
    }
    false
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoFilereaderInnerhtml>();
}
