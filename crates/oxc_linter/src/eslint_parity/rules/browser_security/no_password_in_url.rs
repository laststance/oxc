use cow_utils::CowUtils;
use std::{borrow::Cow, sync::LazyLock};

use lazy_regex::Regex;

use oxc_ast::{
    AstKind,
    ast::{Expression, TemplateLiteral},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{estree_ancestors, js_regex},
        browser_security_sensitive::identifier_words,
        js_text::{js_text, literal_value},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPasswordInUrl;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a password in a URL, either before the `@` or in the fragment.
    ///
    /// ### Why is this bad?
    ///
    /// URLs end up in server logs, browser history and `Referer` headers.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// fetch("https://admin:hunter2@example.com");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fetch("https://example.com", { headers: { authorization } });
    /// ```
    NoPasswordInUrl,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Disallow passwords in URLs.",
);

/// Stands for a part of the string that the code does not spell out.
const OPAQUE: &str = "\u{1}";

/// Run on lowercase text, as the original ignores case.
static HTTP_URL: LazyLock<Regex> =
    LazyLock::new(|| js_regex(r#"(?-u:\b)(?:https?|ftps?|wss?)://([^/?#\s'"`<>]*)"#));
static FRAGMENT_PARAMETER: LazyLock<Regex> = LazyLock::new(|| js_regex(r"[#&]([^=&#\s\x01]+)="));

/// Whether the text holds `user:password@host`.
fn has_userinfo_password(text: &str) -> bool {
    HTTP_URL.captures_iter(&text.cow_to_ascii_lowercase()).any(|captures| {
        let authority = &captures[1];
        let Some(at) = authority.rfind('@') else { return false };
        authority[..at].find(':').is_some_and(|colon| colon + 1 < at)
    })
}

/// Whether a parameter after `#` is named like a password.
fn has_fragment_password(text: &str) -> bool {
    let Some(hash) = text.find('#') else { return false };
    FRAGMENT_PARAMETER.captures_iter(&text[hash..]).any(|captures| {
        identifier_words(&captures[1]).last().is_some_and(|word| {
            matches!(word.as_str(), "password" | "passwd" | "pwd" | "passphrase")
        })
    })
}

/// The text of a template, with the parts that are written out filled in.
fn fold_template<'a>(template: &'a TemplateLiteral<'a>, ctx: &LintContext<'a>) -> String {
    let mut text = String::new();
    for (index, quasi) in template.quasis.iter().enumerate() {
        let value = &quasi.value;
        text.push_str(&value.cooked.map_or(Cow::Borrowed(value.raw.as_str()), js_text));
        if let Some(part) = template.expressions.get(index) {
            text.push_str(&fold(part, ctx).unwrap_or(Cow::Borrowed(OPAQUE)));
        }
    }
    text
}

/// `foldUrlText`: the string that an expression builds, as far as the code shows it.
fn fold<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::StringLiteral(literal) => Some(js_text(literal.value)),
        Expression::TemplateLiteral(template) => Some(Cow::Owned(fold_template(template, ctx))),
        Expression::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
            let part = |side| fold(side, ctx).unwrap_or(Cow::Borrowed(OPAQUE));
            Some(Cow::Owned(part(&binary.left).into_owned() + &part(&binary.right)))
        }
        _ => None,
    }
}

impl Rule for NoPasswordInUrl {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let text = match node.kind() {
            AstKind::StringLiteral(literal) => literal_value(literal, ctx),
            AstKind::TemplateLiteral(template) => Cow::Owned(fold_template(template, ctx)),
            AstKind::BinaryExpression(binary) if binary.operator == BinaryOperator::Addition => {
                let part = |side| fold(side, ctx).unwrap_or(Cow::Borrowed(OPAQUE));
                Cow::Owned(part(&binary.left).into_owned() + &part(&binary.right))
            }
            _ => return,
        };
        // The whole string is checked once, at its outermost node
        let is_part = match estree_ancestors(node.id(), ctx).next() {
            Some(AstKind::BinaryExpression(parent)) => parent.operator == BinaryOperator::Addition,
            Some(AstKind::TemplateLiteral(_)) => true,
            _ => false,
        };
        if is_part || !(has_userinfo_password(&text) || has_fragment_password(&text)) {
            return;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn("🔒 CWE-521 OWASP:A07-Authentication CVSS:5.3 | Prevent passwords in URLs detected - this is a security risk | CRITICAL\n   Fix: Review and apply secure practices | https://cwe.mitre.org/data/definitions/521.html")
                .with_label(node.kind().span()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPasswordInUrl>();
}
