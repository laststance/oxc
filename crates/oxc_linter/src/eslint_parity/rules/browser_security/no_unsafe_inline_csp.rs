use cow_utils::CowUtils;
use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::node::NodeId;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            browser_security::{es_parent, is_test_file, key_name},
            browser_security_csp::split_whitespace,
            js_text::{js_text, js_trim, literal_value},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

const MESSAGE: &str = "🔒 CWE-79 OWASP:A03-Injection CVSS:7.5 | 'unsafe-inline' in a script-governing CSP directive allows inline scripts to execute, defeating XSS protection. | HIGH [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Use nonces or hashes instead: script-src 'nonce-abc123' or script-src 'sha256-...' | https://developer.mozilla.org/en-US/docs/Web/HTTP/CSP";
const STYLE_MESSAGE: &str = "🔒 CWE-79 OWASP:A03-Injection CVSS:4.3 | 'unsafe-inline' in style-src allows inline styles, which an injected <style> or style attribute can use for CSS injection (data exfiltration through selectors, UI redressing). | MEDIUM [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Move styles to stylesheets, or allow them by nonce or hash: style-src 'nonce-abc123' | https://developer.mozilla.org/en-US/docs/Web/HTTP/Headers/Content-Security-Policy/style-src";

static DIRECTIVE_NAME: Lazy<Regex> = lazy_regex!(
    r"^(?i-u:default|script|style|img|connect|font|frame|media|object|worker|child|manifest|prefetch|base|form)-(?i-u:src|uri|action)(?i-u:-elem|-attr)?$"
);
/// One source in a source list: `'self'`, `https:`, `https://host` or `*.host`.
static SOURCE_EXPRESSION: Lazy<Regex> = lazy_regex!(
    r"^(?:'[^'\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+'|[a-zA-Z][a-zA-Z0-9+.-]*:|[a-zA-Z][a-zA-Z0-9+.-]*://[^\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+|\*(?:\.[^\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]+)?)$"
);
static CSP_NAME: Lazy<Regex> = lazy_regex!(
    r"^(?:(?i-u:content-security-policy(-report-only)?)|(?i-u:contentsecuritypolicy(reportonly)?)|(?i-u:csp))$"
);
static HTTP_EQUIV: Lazy<Regex> = lazy_regex!(r"^(?i-u:http-?equiv)$");

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoUnsafeInlineCsp(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Report nothing in test files.
    allow_in_tests: bool,
    /// Also report `'unsafe-inline'` that only permits inline styles.
    check_style_src: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_in_tests: true, check_style_src: false }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `'unsafe-inline'` in a Content Security Policy.
    ///
    /// ### Why is this bad?
    ///
    /// Injected inline scripts run again, so the policy no longer stops cross-site scripting.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const policy = "script-src 'self' 'unsafe-inline'";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const policy = "script-src 'self' 'nonce-abc123'";
    /// ```
    NoUnsafeInlineCsp,
    browser_security,
    restriction,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `'unsafe-inline'` in a Content Security Policy.",
);

impl Rule for NoUnsafeInlineCsp {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        if self.0.allow_in_tests && is_test_file(ctx.file_path(), ctx.cwd()) {
            return;
        }
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::StringLiteral(literal) => {
                    let value = literal_value(literal, ctx);
                    self.check(ctx, node.id(), literal.span, &value);
                }
                AstKind::TemplateLiteral(template) => {
                    let value: String =
                        template.quasis.iter().map(|quasi| quasi.value.raw.as_str()).collect();
                    self.check(ctx, node.id(), template.span, &value);
                }
                _ => {}
            }
        }
    }
}

impl NoUnsafeInlineCsp {
    /// Judges the text of one literal or template.
    fn check(&self, ctx: &LintContext<'_>, node_id: NodeId, span: Span, value: &str) {
        if !value
            .as_bytes()
            .windows(15)
            .any(|window| window.eq_ignore_ascii_case(b"'unsafe-inline'"))
        {
            return;
        }
        let report = |message| ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
        let (mut named, mut script, mut style) = (false, false, false);
        for policy in value.split(',') {
            let enabled = policy_enables(policy);
            named |= enabled.0;
            script |= enabled.1;
            style |= enabled.2;
        }
        if named {
            if script {
                report(MESSAGE);
            } else if self.0.check_style_src && style {
                report(STYLE_MESSAGE);
            }
            return;
        }
        // A list without directive names counts only where a policy is expected
        if is_at_csp_sink(ctx, node_id)
            && !js_trim(value).is_empty()
            && split_whitespace(value).all(|token| SOURCE_EXPRESSION.is_match(token))
        {
            report(MESSAGE);
        }
    }
}

/// Whether a policy names a directive, and whether it lets inline scripts and styles run.
fn policy_enables(policy: &str) -> (bool, bool, bool) {
    let directives: Vec<(String, bool)> = policy
        .split(';')
        .filter_map(|segment| {
            let mut tokens = segment
                .split(|char| matches!(char, '"' | '<' | '>' | '=') || is_whitespace(char))
                .filter(|token| !token.is_empty());
            let name = tokens.find(|token| DIRECTIVE_NAME.is_match(token))?;
            let name = name.cow_to_ascii_lowercase().into_owned();
            let inline = tokens.any(|token| token.eq_ignore_ascii_case("'unsafe-inline'"));
            Some((name, inline))
        })
        .collect();
    let has_name = |wanted: &str| directives.iter().any(|(name, _)| name == wanted);
    let enables = |own: &str| {
        let governing = [own.to_string(), format!("{own}-elem"), format!("{own}-attr")];
        directives.iter().any(|(name, inline)| {
            *inline && (governing.contains(name) || (name == "default-src" && !has_name(own)))
        })
    };
    (!directives.is_empty(), enables("script-src"), enables("style-src"))
}

/// Whether the node stands where a program hands a policy to the browser.
fn is_at_csp_sink(ctx: &LintContext<'_>, node_id: NodeId) -> bool {
    let parent = es_parent(node_id, ctx);
    match parent.kind() {
        AstKind::CallExpression(call) => {
            let is_second = call
                .arguments
                .get(1)
                .and_then(Argument::as_expression)
                .is_some_and(|argument| argument.without_parentheses().node_id() == node_id);
            if is_second {
                return call.arguments.first().and_then(Argument::as_expression).is_some_and(
                    |first| match first.without_parentheses() {
                        Expression::StringLiteral(name) => CSP_NAME.is_match(&js_text(name.value)),
                        _ => false,
                    },
                );
            }
        }
        AstKind::ObjectProperty(property)
            if property.value.without_parentheses().node_id() == node_id =>
        {
            return key_name(&property.key).is_some_and(|name| CSP_NAME.is_match(&name));
        }
        _ => {}
    }
    // `content` of a `<meta http-equiv="Content-Security-Policy">`
    let attribute = if matches!(parent.kind(), AstKind::JSXAttribute(_)) {
        parent
    } else {
        es_parent(parent.id(), ctx)
    };
    let AstKind::JSXAttribute(content) = attribute.kind() else { return false };
    if !matches!(&content.name, JSXAttributeName::Identifier(name) if name.name == "content") {
        return false;
    }
    let AstKind::JSXOpeningElement(element) = es_parent(attribute.id(), ctx).kind() else {
        return false;
    };
    element.attributes.iter().any(|item| {
        let JSXAttributeItem::Attribute(other) = item else { return false };
        let JSXAttributeName::Identifier(name) = &other.name else { return false };
        let Some(JSXAttributeValue::StringLiteral(value)) = &other.value else { return false };
        HTTP_EQUIV.is_match(&name.name) && CSP_NAME.is_match(&literal_value(value, ctx))
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeInlineCsp>();
}
