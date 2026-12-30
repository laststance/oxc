use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Argument};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security_b::{
            BEARER_CREDENTIAL_TERMS, Member, MemberKey, NON_BEARER_SECRET_TERMS, is_test_file,
            names_secret,
        },
        browser_security_b_storage::{is_provable_jwt, key_text, storage_area},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSensitiveSessionstorage(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
    /// Extra whole-word key terms to treat as sensitive.
    additional_patterns: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_in_tests: true, additional_patterns: vec![] }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows storing a password, a key or a regulated identifier in `sessionStorage`.
    ///
    /// ### Why is this bad?
    ///
    /// Every script on the page can read it, so one injected script takes it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// sessionStorage.setItem("password", password);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// sessionStorage.setItem("step", step);
    /// ```
    NoSensitiveSessionstorage,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow storing secrets in `sessionStorage`.",
);

const SESSION_STORAGE: [&str; 1] = ["sessionStorage"];

impl NoSensitiveSessionstorage {
    fn check(&self, key: &str, is_jwt: bool, span: Span, ctx: &LintContext<'_>) {
        // `no-jwt-in-storage` owns bearer credentials
        let is_secret = || {
            let mut terms: Vec<&str> = NON_BEARER_SECRET_TERMS.to_vec();
            terms.extend(self.0.additional_patterns.iter().map(CompactStr::as_str));
            names_secret(key, &terms)
        };
        if names_secret(key, &BEARER_CREDENTIAL_TERMS) || is_jwt || !is_secret() {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-922 OWASP:A02-Cryptographic CVSS:7.5 | Storing sensitive data \"{key}\" in sessionStorage exposes it to XSS attacks. Any malicious script can read sessionStorage. | HIGH\n   Fix: Store sensitive data in HttpOnly cookies or use secure server-side sessions. | https://cheatsheetseries.owasp.org/cheatsheets/HTML5_Security_Cheat_Sheet.html#local-storage"
            ))
            .with_label(span),
        );
    }
}

impl Rule for NoSensitiveSessionstorage {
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
                if callee.member_name(Some(semantic)).is_none_or(|name| name != "setItem")
                    || storage_area(callee.object, semantic, &SESSION_STORAGE).is_none()
                {
                    return;
                }
                let Some(value) = call.arguments.get(1) else { return };
                let Some(key) = call
                    .arguments
                    .first()
                    .and_then(Argument::as_expression)
                    .and_then(|key| key_text(key, semantic, true))
                else {
                    return;
                };
                let is_jwt = value
                    .as_expression()
                    .is_some_and(|value| is_provable_jwt(value, semantic, true));
                self.check(&key, is_jwt, call.span, ctx);
            }
            AstKind::AssignmentExpression(assignment) => {
                let Some(target) = Member::of_target(&assignment.left) else { return };
                if storage_area(target.object, semantic, &SESSION_STORAGE).is_none() {
                    return;
                }
                let key = match target.key {
                    MemberKey::Computed(property) => key_text(property, semantic, true),
                    _ => target.member_name(None),
                };
                let Some(key) = key else { return };
                let is_jwt = is_provable_jwt(&assignment.right, semantic, true);
                self.check(&key, is_jwt, assignment.span, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSensitiveSessionstorage>();
}
