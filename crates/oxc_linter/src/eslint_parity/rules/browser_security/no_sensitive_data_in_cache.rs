use std::borrow::Cow;

use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, ArrayExpressionElement, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::{ContextHost, LintContext},
    eslint_parity::utils::{
        browser_security_b::{
            BEARER_CREDENTIAL_TERMS, Member, NON_BEARER_SECRET_TERMS, identifier_name,
            is_test_file, names_secret,
        },
        browser_security_b_storage::{is_cache_receiver, key_text},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoSensitiveDataInCache(Box<Config>);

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
    /// Disallows putting the response of a URL that names a credential into Cache Storage.
    ///
    /// ### Why is this bad?
    ///
    /// The response is written to disk, outlives the session and is open to any script on the
    /// origin.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const cache = await caches.open("v1");
    /// await cache.add("/api/token");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const cache = await caches.open("v1");
    /// await cache.add("/logo.png");
    /// ```
    NoSensitiveDataInCache,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow caching credential-bearing responses in Cache Storage.",
);

/// The URL of a cache entry, written as text, `new Request(…)` or `new URL(…)`.
fn resource_url<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) -> Option<Cow<'a, str>> {
    let expression = expression.without_parentheses();
    if let Expression::NewExpression(new) = expression
        && matches!(identifier_name(&new.callee), Some("Request" | "URL"))
    {
        return key_text(new.arguments.first()?.as_expression()?, ctx.semantic(), true);
    }
    key_text(expression, ctx.semantic(), true)
}

/// Reports the cache write if its URL names a credential or a secret.
fn check(url: &str, span: Span, ctx: &LintContext<'_>) {
    if !names_secret(url, &BEARER_CREDENTIAL_TERMS) && !names_secret(url, &NON_BEARER_SECRET_TERMS)
    {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn(format!(
            "🔒 CWE-524 OWASP:A01-Broken CVSS:5.3 | Caching \"{url}\" in the Cache Storage API writes its response to disk, where it outlives the session and is readable by any script on the origin. | MEDIUM\n   Fix: Do not precache authenticated endpoints. Serve them network-only and let the server send Cache-Control: no-store. | https://cwe.mitre.org/data/definitions/524.html"
        ))
        .with_label(span),
    );
}

impl Rule for NoSensitiveDataInCache {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn should_run(&self, ctx: &ContextHost) -> bool {
        !(self.0.allow_in_tests && is_test_file(ctx.file_path()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Some(callee) = Member::of(&call.callee) else { return };
        let Some(method) = callee.member_name(Some(ctx.semantic())) else { return };
        if !matches!(method.as_ref(), "put" | "add" | "addAll")
            || !is_cache_receiver(callee.object, ctx.semantic())
        {
            return;
        }
        let Some(first) = call.arguments.first().and_then(Argument::as_expression) else { return };
        if method != "addAll" {
            if let Some(url) = resource_url(first, ctx) {
                check(&url, call.span, ctx);
            }
            return;
        }
        let Expression::ArrayExpression(array) = first.without_parentheses() else { return };
        for element in array.elements.iter().filter_map(ArrayExpressionElement::as_expression) {
            if let Some(url) = resource_url(element, ctx) {
                check(&url, call.span, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSensitiveDataInCache>();
}
