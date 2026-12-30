use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security_b::{
            BEARER_CREDENTIAL_TERMS, Member, MemberKey, is_test_file, names_secret, static_string,
        },
        browser_security_b_storage::{is_provable_jwt, key_text, storage_area},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoJwtInStorage(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
    /// Whole words that name a bearer credential. Replaces the default vocabulary.
    bearer_patterns: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_in_tests: true,
            bearer_patterns: BEARER_CREDENTIAL_TERMS.map(CompactStr::from).to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows storing a JWT or another bearer credential in web storage.
    ///
    /// ### Why is this bad?
    ///
    /// Injected code can read the token and act as the user.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// localStorage.setItem("accessToken", token);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// localStorage.setItem("theme", theme);
    /// ```
    NoJwtInStorage,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow storing JWTs and other bearer credentials in web storage.",
);

const WEB_STORAGE: [&str; 2] = ["localStorage", "sessionStorage"];

/// Whether the value is a flag or a number, which cannot be a credential.
fn is_not_a_credential(value: &Expression<'_>) -> bool {
    match static_string(value) {
        Some(text) => {
            let text = text.cow_to_ascii_lowercase();
            matches!(&*text, "true" | "false" | "yes" | "no" | "on" | "off" | "null" | "undefined")
                || (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit()))
        }
        None => matches!(
            value.without_parentheses(),
            Expression::BooleanLiteral(_) | Expression::NumericLiteral(_)
        ),
    }
}

impl NoJwtInStorage {
    fn check<'a>(
        &self,
        key: Option<&str>,
        value: Option<&'a Expression<'a>>,
        storage: &str,
        span: Span,
        ctx: &LintContext<'a>,
    ) {
        // A token is a token whatever the key says. Otherwise the key has to name one.
        if !value.is_some_and(|value| is_provable_jwt(value, ctx.semantic(), true))
            && (value.is_some_and(is_not_a_credential)
                || !key.is_some_and(|key| names_secret(key, &self.0.bearer_patterns)))
        {
            return;
        }
        let key = key.unwrap_or("<dynamic>");
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-922 OWASP:A02-Cryptographic CVSS:8.1 | Storing bearer credential \"{key}\" in {storage} exposes it to XSS attacks. Any malicious script can steal the token and impersonate the user. | HIGH\n   Fix: Store JWTs in HttpOnly cookies set by the server. | https://auth0.com/docs/secure/security-guidance/data-security/token-storage"
            ))
            .with_label(span),
        );
    }
}

impl Rule for NoJwtInStorage {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let semantic = ctx.semantic();
        match node.kind() {
            AstKind::CallExpression(call) => {
                let Some(callee) = Member::of(&call.callee) else { return };
                if callee.member_name(Some(semantic)).is_none_or(|name| name != "setItem") {
                    return;
                }
                let Some(storage) = storage_area(callee.object, semantic, &WEB_STORAGE) else {
                    return;
                };
                let key = call
                    .arguments
                    .first()
                    .and_then(Argument::as_expression)
                    .and_then(|key| key_text(key, semantic, true));
                let value = call.arguments.get(1).and_then(Argument::as_expression);
                self.check(key.as_deref(), value, &storage, call.span, ctx);
            }
            AstKind::AssignmentExpression(assignment) => {
                let Some(target) = Member::of_target(&assignment.left) else { return };
                let Some(storage) = storage_area(target.object, semantic, &WEB_STORAGE) else {
                    return;
                };
                let key = match target.key {
                    MemberKey::Computed(property) => key_text(property, semantic, true),
                    _ => target.member_name(None),
                };
                let value = Some(&assignment.right);
                self.check(key.as_deref(), value, &storage, assignment.span, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoJwtInStorage>();
}
