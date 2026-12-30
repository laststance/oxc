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
        browser_security_sensitive::{BEARER_CREDENTIAL_TERMS, names_secret},
        browser_security_storage::{
            cookie_name_from, is_cookie_deletion, is_document_cookie, static_cookie_text,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoCookieAuthTokens(Box<Config>);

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
    /// Disallows setting a cookie that holds an auth token from JavaScript.
    ///
    /// ### Why is this bad?
    ///
    /// A cookie set from JavaScript is never `HttpOnly`, so injected code can read it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// document.cookie = `authToken=${token}; Secure`;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// document.cookie = "theme=dark; Secure";
    /// ```
    NoCookieAuthTokens,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow storing auth tokens in cookies from JavaScript.",
);

impl Rule for NoCookieAuthTokens {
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
        if !names_secret(name, &self.0.bearer_patterns) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-1004 OWASP:A02-Cryptographic CVSS:8.5 | Setting the \"{name}\" cookie from JavaScript means it is not HttpOnly, so any XSS can read the credential and replay it. | HIGH\n   Fix: Set auth cookies from the server with the HttpOnly flag. | https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html#httponly-attribute"
            ))
            .with_label(assignment.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCookieAuthTokens>();
}
