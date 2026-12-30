use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::is_test_file,
        browser_security_urls::{
            is_loopback_url, is_reserved_example_url, is_websocket_constructor,
        },
        js_text::js_text,
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-319 OWASP:A02-Cryptographic CVSS:7.5 | WebSocket connection uses unencrypted ws:// protocol. Data transmitted is vulnerable to MITM attacks and eavesdropping. | HIGH\n   Fix: Use wss:// (WebSocket Secure) instead of ws:// for encrypted connections. | https://developer.mozilla.org/en-US/docs/Web/API/WebSocket";
const SUGGESTION: &str = "ℹ️ Replace ws:// with wss:// for encrypted connection | LOW\n   Fix: Change 'ws://' to 'wss://' | https://developer.mozilla.org/en-US/docs/Web/API/WebSocket";

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireWebsocketWss(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Report nothing in test files.
    allow_in_tests: bool,
    /// Accept `ws://` to this machine.
    allow_localhost: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_in_tests: true, allow_localhost: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `wss://` in the URL that `new WebSocket` gets.
    ///
    /// ### Why is this bad?
    ///
    /// Anyone on the network can read and change what travels over `ws://`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// new WebSocket("ws://chat.acme.io");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// new WebSocket("wss://chat.acme.io");
    /// ```
    RequireWebsocketWss,
    browser_security,
    restriction,
    fix_suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Require `wss://` for `new WebSocket`.",
);

impl Rule for RequireWebsocketWss {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        for node in ctx.nodes().iter() {
            let AstKind::NewExpression(new) = node.kind() else { continue };
            if !is_websocket_constructor(&new.callee) {
                continue;
            }
            let Some(url) = new.arguments.first().and_then(Argument::as_expression) else {
                continue;
            };
            match url.without_parentheses() {
                Expression::StringLiteral(literal) => {
                    let value = js_text(literal.value);
                    if !self.is_non_transmitting(&value) && is_cleartext(&value) {
                        report_literal(ctx, literal.span);
                    }
                }
                Expression::TemplateLiteral(template) => {
                    let Some(first) = template.quasis.first() else { continue };
                    let first = first.value.raw.as_str();
                    if !is_cleartext(first) {
                        continue;
                    }
                    let authority = first[5..].split(['/', '?', '#']).next().unwrap_or_default();
                    if self.is_non_transmitting(&format!("ws://{authority}")) {
                        continue;
                    }
                    report_template(ctx, template.span());
                }
                _ => {}
            }
        }
    }
}

impl RequireWebsocketWss {
    fn is_non_transmitting(&self, url: &str) -> bool {
        (self.0.allow_localhost && is_loopback_url(url)) || is_reserved_example_url(url)
    }
}

/// `/^ws:\/\//i`
fn is_cleartext(value: &str) -> bool {
    value.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("ws://"))
}

/// The source with `ws://` replaced, if it starts right after the quote. Escapes can hide it.
fn secured(ctx: &LintContext<'_>, span: Span) -> Option<String> {
    let source = ctx.source_range(span);
    let quote = source.chars().next()?.len_utf8();
    is_cleartext(&source[quote..])
        .then(|| format!("{}wss://{}", &source[..quote], &source[quote + 5..]))
}

fn report_literal(ctx: &LintContext<'_>, span: Span) {
    let diagnostic = OxcDiagnostic::warn(MESSAGE).with_label(span);
    let Some(fixed) = secured(ctx, span) else {
        ctx.diagnostic(diagnostic);
        return;
    };
    let suggested = fixed.clone();
    ctx.diagnostics_with_multiple_fixes(
        diagnostic,
        (crate::fixer::FixKind::Fix, |fixer: crate::fixer::RuleFixer<'_, '_>| {
            fixer.replace(span, fixed)
        }),
        (crate::fixer::FixKind::Suggestion, |fixer: crate::fixer::RuleFixer<'_, '_>| {
            fixer.replace(span, suggested).with_message(SUGGESTION)
        }),
    );
}

/// A template gets the suggestion only.
fn report_template(ctx: &LintContext<'_>, span: Span) {
    let diagnostic = OxcDiagnostic::warn(MESSAGE).with_label(span);
    let fixed = secured(ctx, span).unwrap_or_else(|| ctx.source_range(span).to_string());
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        fixer.replace(span, fixed).with_message(SUGGESTION)
    });
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireWebsocketWss>();
}
