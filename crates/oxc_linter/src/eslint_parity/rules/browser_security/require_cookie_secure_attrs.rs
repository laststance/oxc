use cow_utils::CowUtils;
use std::sync::LazyLock;

use lazy_regex::Regex;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security::{Member, is_test_file, js_regex},
        browser_security_storage::{
            cookie_name_from, is_cookie_deletion, is_document_cookie, static_cookie_text,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct RequireCookieSecureAttrs(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Skips test files.
    allow_in_tests: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_in_tests: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the `Secure` and `SameSite` attributes on a cookie set through
    /// `document.cookie`.
    ///
    /// ### Why is this bad?
    ///
    /// Without `Secure` the cookie also travels over HTTP. Without `SameSite` another site can
    /// make the browser send it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// document.cookie = "theme=dark";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// document.cookie = "theme=dark; Secure; SameSite=Strict";
    /// ```
    RequireCookieSecureAttrs,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Require `Secure` and `SameSite` attributes when setting cookies.",
);

const MISSING_SECURE: &str = "🔒 CWE-614 OWASP:A02-Cryptographic CVSS:6.5 | Cookie set without Secure attribute. It will be sent over unencrypted HTTP connections. | MEDIUM\n   Fix: Add Secure attribute: document.cookie = \"name=value; Secure; SameSite=Strict\" | https://developer.mozilla.org/en-US/docs/Web/HTTP/Cookies#restrict_access_to_cookies";
const MISSING_SAME_SITE: &str = "🔒 CWE-352 OWASP:A01-Broken CVSS:6.5 | Cookie set without SameSite attribute. It may be vulnerable to CSRF attacks. | MEDIUM\n   Fix: Add SameSite attribute: document.cookie = \"name=value; SameSite=Strict\" | https://developer.mozilla.org/en-US/docs/Web/HTTP/Headers/Set-Cookie/SameSite";

static SECURE: LazyLock<Regex> = LazyLock::new(|| js_regex(r";\s*secure\s*(?:;|$)"));
static SAME_SITE: LazyLock<Regex> = LazyLock::new(|| js_regex(r";\s*samesite\s*="));

impl Rule for RequireCookieSecureAttrs {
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
        if cookie_name_from(&text).is_none() || is_cookie_deletion(&text) {
            return;
        }
        let lowercase = text.cow_to_ascii_lowercase();
        for (attribute, message) in [(&SECURE, MISSING_SECURE), (&SAME_SITE, MISSING_SAME_SITE)] {
            if !attribute.is_match(&lowercase) {
                ctx.diagnostic(OxcDiagnostic::warn(message).with_label(assignment.span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireCookieSecureAttrs>();
}
