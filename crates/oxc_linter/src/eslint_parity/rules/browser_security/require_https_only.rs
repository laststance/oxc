use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::is_test_file,
        browser_security_scope::scope_of,
        browser_security_urls::{is_non_transmitting_url, is_request_call},
        js_text::js_text,
    },
    rule::Rule,
};

const MESSAGE: &str = "🔒 CWE-319 OWASP:A02-Security CVSS:7.5 | Enforce HTTPS for all external requests detected - this is a security risk | HIGH\n   Fix: Review and apply secure practices | https://cwe.mitre.org/data/definitions/319.html";

#[derive(Debug, Default, Clone)]
pub struct RequireHttpsOnly;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires HTTPS in the URL that `fetch` or `axios` gets.
    ///
    /// ### Why is this bad?
    ///
    /// Anyone on the network can read and change a request over plain HTTP.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// fetch("http://api.acme.io/users");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fetch("https://api.acme.io/users");
    /// ```
    RequireHttpsOnly,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Require HTTPS for requests.",
);

impl Rule for RequireHttpsOnly {
    fn run_once(&self, ctx: &LintContext<'_>) {
        if is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            if !is_request_call(call, scope_of(node.id(), ctx), ctx) {
                continue;
            }
            let Some(url) = call.arguments.first().and_then(Argument::as_expression) else {
                continue;
            };
            let url = url.without_parentheses();
            let Some(prefix) = written_prefix(url) else { continue };
            if !prefix.get(..7).is_some_and(|scheme| scheme.eq_ignore_ascii_case("http://")) {
                continue;
            }
            let authority = prefix[7..].split(['/', '?', '#']).next().unwrap_or_default();
            let authority = authority.strip_suffix(':').unwrap_or(authority);
            if !is_non_transmitting_url(&format!("http://{authority}")) {
                ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(url.span()));
            }
        }
    }
}

/// The text that the URL starts with, as far as it is written in the code.
fn written_prefix(expression: &Expression<'_>) -> Option<String> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value).into_owned()),
        Expression::TemplateLiteral(template) => {
            let cooked = template.quasis.first()?.value.cooked?;
            Some(js_text(cooked).into_owned())
        }
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            written_prefix(&binary.left)
        }
        _ => None,
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireHttpsOnly>();
}
