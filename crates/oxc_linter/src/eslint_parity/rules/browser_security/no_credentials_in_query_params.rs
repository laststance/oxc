use cow_utils::CowUtils;
use std::{borrow::Cow, sync::LazyLock};

use lazy_regex::Regex;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::PropertyKey};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{estree_ancestors, join_quasis, js_regex, key_name},
        browser_security_sensitive::identifier_words,
        estree_nodes::identifier_name,
        js_text::literal_value,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoCredentialsInQueryParams(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Property names whose value is a request body rather than a URL.
    body_properties: Vec<CompactStr>,
    /// Credential words a query-parameter name ends in. Replaces the default.
    credential_suffixes: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            body_properties: ["body", "data", "form", "formData"].map(CompactStr::from).to_vec(),
            credential_suffixes: [
                "password",
                "passwd",
                "pwd",
                "passphrase",
                "secret",
                "apikey",
                "api key",
                "access token",
                "refresh token",
                "id token",
                "auth token",
                "session token",
                "bearer token",
                "private token",
            ]
            .map(CompactStr::from)
            .to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a password, key or token in the query string of a URL.
    ///
    /// ### Why is this bad?
    ///
    /// URLs end up in server logs, browser history and `Referer` headers.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// fetch(`/api?access_token=${token}`);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fetch("/api", { headers: { authorization: `Bearer ${token}` } });
    /// ```
    NoCredentialsInQueryParams,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow credentials in URL query parameters.",
);

static QUERY_PARAMETER: LazyLock<Regex> = LazyLock::new(|| js_regex(r"[?&]([^=&?#\s\x01]+)="));
/// Links sent by mail carry a `token` on purpose.
static OUT_OF_BAND_FLOW: LazyLock<Regex> = LazyLock::new(|| {
    js_regex(
        r"/(reset|reset-password|forgot|verify|verify-email|confirm|activate|unsubscribe|magic-?link)(?-u:\b)",
    )
});
static GOOGLE_TOKENINFO: LazyLock<Regex> = LazyLock::new(|| {
    js_regex(
        r"^https://(?:oauth2\.googleapis\.com|www\.googleapis\.com/oauth2/v[0-9])/tokeninfo(?:[?#]|$)",
    )
});

impl NoCredentialsInQueryParams {
    /// Whether a parameter of this name carries a credential.
    fn is_credential(&self, name: &str) -> bool {
        let words = identifier_words(name);
        matches!(words.join(" ").as_str(), "token" | "auth")
            || self
                .0
                .credential_suffixes
                .iter()
                .any(|suffix| words.ends_with(&identifier_words(suffix)))
    }

    /// The first query parameter of the URL that must not be there.
    fn reportable_parameter<'t>(&self, url: &'t str) -> Option<&'t str> {
        QUERY_PARAMETER.captures_iter(url).map(|captures| captures.get(1).unwrap().as_str()).find(
            |name| {
                self.is_credential(name)
                    && !(name.cow_to_lowercase() == "token" && OUT_OF_BAND_FLOW.is_match(url))
                    && !(GOOGLE_TOKENINFO.is_match(url)
                        && matches!(*name, "id_token" | "access_token"))
            },
        )
    }

    /// Whether the string is a request body, which does not end up in a URL.
    fn is_request_body(&self, node: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
        match estree_ancestors(node.id(), ctx).next() {
            Some(AstKind::ObjectProperty(property)) => {
                let is_written = matches!(
                    property.key,
                    PropertyKey::StaticIdentifier(_)
                        | PropertyKey::StaticStringLiteral(_)
                        | PropertyKey::StaticNumericLiteral(_)
                );
                is_written
                    && property.value.without_parentheses().span() == node.kind().span()
                    && key_name(&property.key).is_some_and(|key| {
                        self.0.body_properties.iter().any(|body| body.as_str() == key)
                    })
            }
            Some(AstKind::NewExpression(new)) => {
                identifier_name(&new.callee) == Some("URLSearchParams")
            }
            _ => false,
        }
    }
}

impl Rule for NoCredentialsInQueryParams {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (text, span): (Cow<'a, str>, Span) = match node.kind() {
            AstKind::StringLiteral(literal) => (literal_value(literal, ctx), literal.span),
            AstKind::TemplateLiteral(template) => {
                (Cow::Owned(join_quasis(template, "\u{1}")), template.span)
            }
            _ => return,
        };
        let Some(parameter) = self.reportable_parameter(&text) else { return };
        if self.is_request_body(node, ctx) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-598 | Credentials detected in URL query parameter `{parameter}` - this is a security risk | CRITICAL\n   Fix: Use secure methods: POST body, headers (Authorization), or secure cookies | https://cwe.mitre.org/data/definitions/598.html"
            ))
            .with_label(span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCredentialsInQueryParams>();
}
