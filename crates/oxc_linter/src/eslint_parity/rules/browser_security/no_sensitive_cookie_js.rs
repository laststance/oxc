use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security::{Member, is_test_file},
        browser_security_sensitive::{
            BEARER_CREDENTIAL_TERMS, NON_BEARER_SECRET_TERMS, names_secret,
        },
        browser_security_storage::{
            cookie_name_from, is_cookie_deletion, is_document_cookie, static_cookie_text,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSensitiveCookieJs(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
    /// Whole words that name a secret. Replaces the default vocabulary.
    sensitive_patterns: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow_in_tests: true,
            sensitive_patterns: NON_BEARER_SECRET_TERMS.map(CompactStr::from).to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows setting a cookie that holds a password, a key or a regulated identifier from
    /// JavaScript.
    ///
    /// ### Why is this bad?
    ///
    /// Injected code can read every cookie that JavaScript sets.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// document.cookie = `password=${password}`;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// document.cookie = "theme=dark";
    /// ```
    NoSensitiveCookieJs,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow storing secrets in cookies from JavaScript.",
);

impl Rule for NoSensitiveCookieJs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        let Some(target) = Member::of_target(&assignment.left) else { return };
        if !is_document_cookie(&target) {
            return;
        }
        let Some(text) = static_cookie_text(&assignment.right, ctx, true) else {
            return;
        };
        if is_cookie_deletion(&text) {
            return;
        }
        let Some(name) = cookie_name_from(&text) else { return };
        // `no-cookie-auth-tokens` owns the names of bearer credentials
        if names_secret(name, &BEARER_CREDENTIAL_TERMS)
            || !names_secret(name, &self.0.sensitive_patterns)
        {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-1004 OWASP:A02-Cryptographic CVSS:8.1 | Setting \"{name}\" cookie via document.cookie makes it accessible to XSS attacks. Sensitive cookies should be set server-side with HttpOnly flag. | HIGH\n   Fix: Set the value server-side with HttpOnly, Secure and SameSite flags — or do not put it in a cookie at all. | https://developer.mozilla.org/en-US/docs/Web/HTTP/Cookies#security"
            ))
            .with_label(assignment.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSensitiveCookieJs>();
}
