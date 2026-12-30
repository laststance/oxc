use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{SkipTests, is_test_file},
        browser_security_csp::{
            csp_source_keyword, is_csp_source_list_element, policy_grants_keyword,
        },
        js_text::literal_value,
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-95 OWASP:A03-Injection CVSS:8.1 | 'unsafe-eval' in CSP allows eval(), new Function(), and setTimeout(string). This enables code injection attacks. | HIGH [SOC2,PCI-DSS,ISO27001]\n   Fix: Remove 'unsafe-eval' and refactor code to avoid eval-like patterns. | https://developer.mozilla.org/en-US/docs/Web/HTTP/Headers/Content-Security-Policy/script-src";

const UNSAFE_EVAL: &str = "unsafe-eval";

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnsafeEvalCsp(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `'unsafe-eval'` in a Content Security Policy.
    ///
    /// ### Why is this bad?
    ///
    /// It lets the page run strings as code again, which is what the policy should stop.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const policy = "script-src 'self' 'unsafe-eval'";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const policy = "script-src 'self'";
    /// ```
    NoUnsafeEvalCsp,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow `'unsafe-eval'` in a Content Security Policy.",
);

impl Rule for NoUnsafeEvalCsp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        let report = |span: Span| ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(span));
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    if policy_grants_keyword(&value, UNSAFE_EVAL) {
                        report(literal.span);
                    }
                    if csp_source_keyword(&value) == Some(UNSAFE_EVAL)
                        && is_csp_source_list_element(node.id(), ctx)
                    {
                        report(literal.span);
                    }
                }
                AstKind::TemplateLiteral(template) => {
                    let text: Vec<_> =
                        template.quasis.iter().map(|quasi| quasi.value.raw.as_str()).collect();
                    if policy_grants_keyword(&text.join(" "), UNSAFE_EVAL) {
                        report(template.span);
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeEvalCsp>();
}
