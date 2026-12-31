use serde::Deserialize;

use oxc_ast::{AstKind, ast::Argument};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{SkipTests, is_test_file},
        browser_security_sinks::{PayloadResolver, PayloadSource, dynamic_code_sink},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoWebsocketEval(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows running the data of a WebSocket message as code.
    ///
    /// ### Why is this bad?
    ///
    /// A hostile server, or someone on the wire, can then run any script on the page.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const socket = new WebSocket(url);
    /// socket.onmessage = (event) => {
    ///   eval(event.data);
    /// };
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const socket = new WebSocket(url);
    /// socket.onmessage = (event) => {
    ///   handle(JSON.parse(event.data));
    /// };
    /// ```
    NoWebsocketEval,
    browser_security,
    restriction,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow running WebSocket data as code.",
);

impl Rule for NoWebsocketEval {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        let payloads = PayloadResolver::new(ctx);
        for node in ctx.nodes().iter() {
            let (span, callee, arguments, is_new) = match node.kind() {
                AstKind::CallExpression(call) => (call.span, &call.callee, &call.arguments, false),
                AstKind::NewExpression(new) => (new.span, &new.callee, &new.arguments, true),
                _ => continue,
            };
            // A timer only counts with a string in the code, and that is never a message
            let Some(sink) = dynamic_code_sink(callee, arguments, false, ctx) else { continue };
            let reads_socket = sink
                .code_arguments
                .iter()
                .filter_map(Argument::as_expression)
                .any(|argument| payloads.source_of(argument) == Some(PayloadSource::WebSocket));
            if !reads_socket {
                continue;
            }
            let Some(name) = sink.name else { continue };
            let method = if is_new { format!("new {name}") } else { name.to_string() };
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "🔒 CWE-95 OWASP:A03-Injection CVSS:9.8 | Using {method} with WebSocket data enables remote code execution. A compromised server or MITM attacker can execute arbitrary JavaScript. | CRITICAL [SOC2,PCI-DSS,ISO27001]\n   Fix: Parse WebSocket data as JSON and validate the structure instead of executing it. | https://cwe.mitre.org/data/definitions/95.html"
                ))
                .with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoWebsocketEval>();
}
