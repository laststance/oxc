use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Argument};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{is_test_file, static_string},
        browser_security_sinks::{PayloadResolver, PayloadSource, SinkKind, dynamic_code_sink},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoEval(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "the option names of the original")]
struct Config {
    /// Skip test files.
    allow_in_tests: bool,
    /// Allow `new Function(...)` while still reporting `eval()`.
    allow_function_constructor: bool,
    /// Leave dynamic `eval()` payloads to `node-security/detect-eval-with-expression`.
    defer_dynamic_payloads: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `eval()`, the `Function` constructor, `execScript()` and timers with a string.
    ///
    /// ### Why is this bad?
    ///
    /// Each of them runs a string as code, so data that reaches it can run anything.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// eval(userInput);
    /// setTimeout("refresh()", 100);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// JSON.parse(userInput);
    /// setTimeout(refresh, 100);
    /// ```
    NoEval,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `eval()`, `Function()` and other ways to run a string.",
);

impl Rule for NoEval {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        let payloads = PayloadResolver::new(ctx);
        for node in ctx.nodes().iter() {
            let (span, callee, arguments, is_call) = match node.kind() {
                AstKind::CallExpression(call) => (call.span, &call.callee, &call.arguments, true),
                AstKind::NewExpression(new) => (new.span, &new.callee, &new.arguments, false),
                _ => continue,
            };
            let Some(sink) = dynamic_code_sink(callee, arguments, is_call, ctx) else { continue };
            let sources = || {
                sink.code_arguments
                    .iter()
                    .filter_map(Argument::as_expression)
                    .map(|argument| payloads.source_of(argument))
            };
            // `no-websocket-eval` owns these
            if sources().any(|source| source == Some(PayloadSource::WebSocket)) {
                continue;
            }
            if self.0.allow_function_constructor && sink.name == Some("Function") {
                continue;
            }
            if self.0.defer_dynamic_payloads
                && sink.kind == SinkKind::Direct
                && sink.name != Some("execScript")
            {
                // A payload that is all written strings, or a handler's message, stays here
                let owns_payload = sources().any(|source| source.is_some())
                    || sink
                        .code_arguments
                        .iter()
                        .all(|argument| argument.as_expression().and_then(static_string).is_some());
                if !owns_payload {
                    continue;
                }
            }
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "🔒 CWE-95 OWASP:A05-Injection CVSS:9.8 | Using {} with dynamic input can execute arbitrary code. This is a critical security vulnerability. | CRITICAL [SOC2,PCI-DSS,ISO27001]\n   Fix: Use safe alternatives like JSON.parse() for data, or refactor to avoid dynamic code execution. | https://owasp.org/www-community/attacks/Code_Injection",
                    sink.label
                ))
                .with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoEval>();
}
