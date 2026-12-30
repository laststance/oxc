use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    context::LintContext,
    eslint_parity::utils::browser_security::{
        Member, SkipTests, is_test_file, key_name, static_string,
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-346 OWASP:A01-Broken CVSS:7.5 | postMessage with \"*\" targetOrigin allows any window to receive the message, potentially leaking sensitive data to malicious sites. | HIGH\n   Fix: Specify the exact origin of the target window instead of \"*\". | https://developer.mozilla.org/en-US/docs/Web/API/Window/postMessage#security_concerns";
const SUGGESTION: &str = "ℹ️ Replace wildcard with specific origin | LOW\n   Fix: Use the exact target origin, e.g., 'https://trusted-domain.com' | https://developer.mozilla.org/en-US/docs/Web/API/Window/postMessage";

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoPostmessageWildcardOrigin(SkipTests);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `"*"` as the `targetOrigin` of `postMessage`.
    ///
    /// ### Why is this bad?
    ///
    /// Whatever page the window shows then gets the message, also a hostile one.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// frame.contentWindow.postMessage(data, "*");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// frame.contentWindow.postMessage(data, "https://app.example.com");
    /// ```
    NoPostmessageWildcardOrigin,
    browser_security,
    restriction,
    suggestion,
    config = SkipTests,
    version = "1.100.0",
    short_description = "Disallow `\"*\"` as the target origin of `postMessage`.",
);

impl Rule for NoPostmessageWildcardOrigin {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<SkipTests>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        for node in ctx.nodes().iter() {
            let AstKind::CallExpression(call) = node.kind() else { continue };
            let Some(callee) = Member::of(&call.callee) else { continue };
            if !callee.is_named_one_of(&["postMessage"]) {
                continue;
            }
            let Some(target) = call.arguments.get(1).and_then(Argument::as_expression) else {
                continue;
            };
            let target = target.without_parentheses();
            if static_string(target).is_some_and(|origin| origin == "*") {
                report(ctx, target);
                continue;
            }
            // The options form, `{ targetOrigin: "*" }`
            let Expression::ObjectExpression(options) = target else { continue };
            for property in &options.properties {
                let ObjectPropertyKind::ObjectProperty(property) = property else { continue };
                if key_name(&property.key).is_some_and(|name| name == "targetOrigin")
                    && static_string(&property.value).is_some_and(|origin| origin == "*")
                {
                    report(ctx, property.value.without_parentheses());
                }
            }
        }
    }
}

fn report(ctx: &LintContext<'_>, origin: &Expression<'_>) {
    let span = origin.span();
    ctx.diagnostic_with_suggestion(OxcDiagnostic::warn(MESSAGE).with_label(span), |fixer| {
        fixer.replace(span, "'https://your-domain.com'").with_message(SUGGESTION)
    });
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPostmessageWildcardOrigin>();
}
