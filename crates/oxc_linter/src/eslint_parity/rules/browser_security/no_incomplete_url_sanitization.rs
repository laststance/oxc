use cow_utils::CowUtils;
use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_ecmascript::{ToNumber, WithoutGlobalReferenceInformation};
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_str::CompactStr;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security::Member,
        browser_security_navigation::{Seen, is_attacker_steerable_url},
        estree_nodes::identifier_name,
        js_text::{js_text, js_trim},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoIncompleteUrlSanitization(Box<Config>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Substrings that say a value is a URL, host or origin, ignoring case. Replaces the default.
    url_name_words: Vec<CompactStr>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            url_name_words: [
                "url", "uri", "href", "host", "origin", "domain", "referer", "referrer",
                "endpoint", "link",
            ]
            .map(CompactStr::from)
            .to_vec(),
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows deciding what a URL is with a substring test, or denying `javascript:` without
    /// `data:`.
    ///
    /// ### Why is this bad?
    ///
    /// `https://evil.io/?r=trusted.com` contains `trusted.com`, and a `data:` URL runs script too.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (url.includes("trusted.com")) {
    ///   go(url);
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (new URL(url).hostname === "trusted.com") {
    ///   go(url);
    /// }
    /// ```
    NoIncompleteUrlSanitization,
    browser_security,
    correctness,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow URL substring tests and partial scheme denylists.",
);

const SUBSTRING_HOST_CHECK: &str = "🔒 CWE-020 OWASP:A06-Insecure CVSS:7.5 | A substring test cannot decide the host of a URL — \"https://evil.io/?r=trusted.com\" and \"https://trusted.com.evil.io/\" both contain the string. | HIGH\n   Fix: Parse the URL and compare the host: const { hostname } = new URL(url); hostname === 'trusted.com' || hostname.endsWith('.trusted.com') | https://cwe.mitre.org/data/definitions/20.html";
const SCHEME_DENYLIST: &str = "🔒 CWE-020 OWASP:A06-Insecure CVSS:7.5 | Only \"javascript:\" is denied, so \"data:text/html;base64,…\" still reaches the sink and still executes script. | HIGH\n   Fix: Allowlist instead of denylist: ['http:', 'https:'].includes(new URL(raw, location.origin).protocol) | https://cwe.mitre.org/data/definitions/20.html";

fn report(message: &'static str, span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

/// Whether the text looks like a host name with a common top-level domain.
fn is_host_like(text: &str) -> bool {
    let value = js_trim(text).cow_to_lowercase();
    let value =
        value.strip_prefix("https:").or_else(|| value.strip_prefix("http:")).unwrap_or(&value);
    let value = value.strip_prefix("//").unwrap_or(value);
    let value = value.strip_prefix('.').unwrap_or(value);
    // Drops `:port`
    let value = match value.rsplit_once(':') {
        Some((host, port))
            if (1..=5).contains(&port.len()) && port.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            host
        }
        _ => value,
    };
    let labels: Vec<&str> = value.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        })
        && matches!(
            *labels.last().unwrap_or(&""),
            "com"
                | "net"
                | "org"
                | "io"
                | "dev"
                | "co"
                | "app"
                | "ai"
                | "edu"
                | "gov"
                | "mil"
                | "info"
                | "biz"
                | "me"
                | "us"
                | "uk"
                | "ca"
                | "de"
                | "fr"
                | "jp"
                | "cn"
                | "au"
                | "eu"
                | "xyz"
                | "cloud"
                | "tv"
                | "online"
                | "site"
                | "store"
                | "link"
                | "tech"
                | "local"
        )
}

/// The name that says what a receiver holds, seen through `trim()`, `String()` and the like.
fn receiver_name<'a>(expression: &'a Expression<'a>) -> Option<std::borrow::Cow<'a, str>> {
    let expression = expression.without_parentheses();
    if let Some(name) = identifier_name(expression) {
        return Some(name.into());
    }
    if let Some(member) = Member::of(expression) {
        return member.property_name();
    }
    let Expression::CallExpression(call) = expression else { return None };
    if let Some(callee) = Member::of(&call.callee)
        && callee.is_named_one_of(&[
            "trim",
            "trimStart",
            "trimEnd",
            "toLowerCase",
            "toUpperCase",
            "toString",
            "normalize",
            "valueOf",
        ])
    {
        return receiver_name(callee.object);
    }
    if identifier_name(&call.callee) == Some("String") {
        return receiver_name(call.arguments.first()?.as_expression()?);
    }
    None
}

/// The number that a literal, possibly negated, stands for.
fn literal_number(expression: &Expression<'_>) -> Option<f64> {
    match expression.without_parentheses() {
        Expression::NumericLiteral(literal) => Some(literal.value),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::UnaryNegation => {
            let argument = unary.argument.without_parentheses();
            if !argument.is_literal() {
                return None;
            }
            // `-"1"` and `-true` are numbers too
            Some(-argument.to_number(&WithoutGlobalReferenceInformation {})?)
        }
        _ => None,
    }
}

/// The scripting scheme that a tested string starts with.
fn scheme_of(text: &str) -> Option<&'static str> {
    let value = js_trim(text).cow_to_lowercase();
    ["javascript:", "data:", "vbscript:"].into_iter().find(|scheme| value.starts_with(scheme))
}

/// The scripting scheme that a tested pattern mentions.
fn scheme_of_pattern(pattern: &str) -> Option<&'static str> {
    let value = pattern.cow_to_lowercase().cow_replace('\\', "").into_owned();
    ["javascript:", "data:", "vbscript:"].into_iter().find(|scheme| value.contains(scheme))
}

/// The ESTree parent of a node.
fn parent_of<'a>(node_id: NodeId, ctx: &LintContext<'a>) -> Option<(NodeId, AstKind<'a>)> {
    ctx.nodes()
        .ancestors(node_id)
        .map(|node| (node.id(), node.kind()))
        .find(|(_, kind)| !matches!(kind, AstKind::ParenthesizedExpression(_)))
}

/// Whether the value of the node decides what happens next.
fn is_guard_position(node_id: NodeId, ctx: &LintContext<'_>) -> bool {
    let span = ctx.nodes().kind(node_id).span();
    let is_test = |test: &Expression<'_>| test.without_parentheses().span() == span;
    match parent_of(node_id, ctx) {
        Some((
            _,
            AstKind::IfStatement(_)
            | AstKind::WhileStatement(_)
            | AstKind::DoWhileStatement(_)
            | AstKind::LogicalExpression(_)
            | AstKind::ReturnStatement(_)
            | AstKind::VariableDeclarator(_)
            | AstKind::ArrowFunctionExpression(_),
        )) => true,
        Some((_, AstKind::ConditionalExpression(conditional))) => is_test(&conditional.test),
        Some((_, AstKind::ForStatement(statement))) => statement.test.as_ref().is_some_and(is_test),
        Some((_, AstKind::UnaryExpression(unary))) => unary.operator == UnaryOperator::LogicalNot,
        _ => false,
    }
}

/// Whether the comparison around an `indexOf` asks "does it contain this".
fn is_containment(call: Span, parent: AstKind<'_>) -> bool {
    let AstKind::BinaryExpression(binary) = parent else { return false };
    let call_is_left = binary.left.without_parentheses().span() == call;
    let other = if call_is_left { &binary.right } else { &binary.left };
    let Some(bound) = literal_number(other) else { return false };
    let mut operator = binary.operator;
    if !call_is_left {
        operator = match operator {
            BinaryOperator::GreaterThan => BinaryOperator::LessThan,
            BinaryOperator::LessThan => BinaryOperator::GreaterThan,
            BinaryOperator::GreaterEqualThan => BinaryOperator::LessEqualThan,
            BinaryOperator::LessEqualThan => BinaryOperator::GreaterEqualThan,
            operator => operator,
        };
    }
    #[expect(clippy::float_cmp, reason = "the original compares with these exact numbers")]
    match operator {
        BinaryOperator::StrictInequality
        | BinaryOperator::Inequality
        | BinaryOperator::GreaterThan => bound == -1.0,
        BinaryOperator::GreaterEqualThan => bound == 0.0,
        _ => false,
    }
}

/// The schemes one function tests for, and where it first tests for `javascript:`.
#[derive(Default)]
struct SchemeTests {
    tests_data: bool,
    first_javascript: Option<Span>,
}

/// The scheme tests of a file, by function.
#[derive(Default)]
struct Denylists {
    /// In the order the functions were first seen testing.
    list: Vec<SchemeTests>,
    by_function: FxHashMap<NodeId, usize>,
}

impl Denylists {
    /// Notes that the node at `at` tests for the scheme that `needle` spells.
    fn add(&mut self, at: NodeId, needle: &Expression<'_>, ctx: &LintContext<'_>) {
        if !is_guard_position(at, ctx) {
            return;
        }
        let scheme = match needle.without_parentheses() {
            Expression::StringLiteral(literal) => scheme_of(&js_text(literal.value)),
            Expression::RegExpLiteral(literal) => scheme_of_pattern(&literal.regex.pattern.text),
            _ => None,
        };
        let Some(scheme) = scheme else { return };
        let function = std::iter::once(at)
            .chain(ctx.nodes().ancestor_ids(at))
            .find(|id| {
                matches!(
                    ctx.nodes().kind(*id),
                    AstKind::Function(_)
                        | AstKind::ArrowFunctionExpression(_)
                        | AstKind::Program(_)
                )
            })
            .unwrap_or(at);
        let index = *self.by_function.entry(function).or_insert_with(|| {
            self.list.push(SchemeTests::default());
            self.list.len() - 1
        });
        let tests = &mut self.list[index];
        tests.tests_data |= scheme == "data:";
        if scheme == "javascript:" && tests.first_javascript.is_none() {
            tests.first_javascript = Some(ctx.nodes().kind(at).span());
        }
    }
}

impl NoIncompleteUrlSanitization {
    /// Whether the receiver is named like a URL, or is one that a stranger controls.
    fn is_url<'a>(&self, receiver: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
        let named = receiver_name(receiver).is_some_and(|name| {
            let name = name.cow_to_lowercase();
            self.0.url_name_words.iter().any(|word| name.contains(&*word.cow_to_lowercase()))
        });
        named || is_attacker_steerable_url(receiver, ctx, &mut Seen::default())
    }

    /// `url.includes("trusted.com")` or `url.indexOf("trusted.com") !== -1` as a decision.
    fn check_substring<'a>(
        &self,
        node_id: NodeId,
        call: &'a CallExpression<'a>,
        method: &str,
        receiver: &'a Expression<'a>,
        ctx: &LintContext<'a>,
    ) {
        if !matches!(method, "includes" | "indexOf" | "lastIndexOf") || call.arguments.len() != 1 {
            return;
        }
        let needle = call.arguments[0].as_expression().map(Expression::without_parentheses);
        let Some(Expression::StringLiteral(needle)) = needle else { return };
        if !is_host_like(&js_text(needle.value)) {
            return;
        }
        if method == "includes" {
            if is_guard_position(node_id, ctx) && self.is_url(receiver, ctx) {
                report(SUBSTRING_HOST_CHECK, call.span, ctx);
            }
            return;
        }
        let Some((parent_id, parent)) = parent_of(node_id, ctx) else { return };
        if is_containment(call.span, parent)
            && is_guard_position(parent_id, ctx)
            && self.is_url(receiver, ctx)
        {
            report(SUBSTRING_HOST_CHECK, parent.span(), ctx);
        }
    }
}

impl Rule for NoIncompleteUrlSanitization {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    // One pass in source order, because a later test of `data:` clears an earlier one
    fn run_once(&self, ctx: &LintContext) {
        let mut denylists = Denylists::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::CallExpression(call) => {
                    let Some(callee) = Member::of(&call.callee) else { continue };
                    let Some(method) = callee.property_name() else { continue };
                    self.check_substring(node.id(), call, &method, callee.object, ctx);
                    if matches!(
                        method.as_ref(),
                        "startsWith"
                            | "endsWith"
                            | "includes"
                            | "indexOf"
                            | "lastIndexOf"
                            | "search"
                            | "match"
                    ) && let Some(needle) = call.arguments.first()
                    {
                        // The comparison around `indexOf` is what decides
                        let at = if method == "indexOf" || method == "lastIndexOf" {
                            parent_of(node.id(), ctx).map(|(id, _)| id)
                        } else {
                            Some(node.id())
                        };
                        if let (Some(at), Some(needle)) = (at, needle.as_expression()) {
                            denylists.add(at, needle, ctx);
                        }
                    }
                    if method == "test" {
                        denylists.add(node.id(), callee.object, ctx);
                    }
                }
                AstKind::BinaryExpression(binary) => {
                    if matches!(
                        binary.operator,
                        BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
                    ) {
                        let left = binary.left.without_parentheses();
                        let literal = if left.is_literal()
                            && !matches!(left, Expression::TemplateLiteral(_))
                        {
                            left
                        } else {
                            &binary.right
                        };
                        denylists.add(node.id(), literal, ctx);
                    }
                }
                _ => {}
            }
        }
        for tests in &denylists.list {
            if let Some(span) = tests.first_javascript
                && !tests.tests_data
            {
                report(SCHEME_DENYLIST, span, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoIncompleteUrlSanitization>();
}
