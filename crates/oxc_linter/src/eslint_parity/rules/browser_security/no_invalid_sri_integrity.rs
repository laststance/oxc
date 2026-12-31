use std::sync::LazyLock;

use cow_utils::CowUtils;
use lazy_regex::Regex;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, Expression, JSXAttributeItem, JSXAttributeName, JSXAttributeValue, JSXElementName,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, js_regex, static_string},
        js_text::jsx_attribute_text,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoInvalidSriIntegrity;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports an `integrity` value that is not a `sha256`, `sha384` or `sha512` digest.
    ///
    /// ### Why is this bad?
    ///
    /// The browser ignores a value it cannot parse, so the file loads with no check at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <script src="https://cdn.example.com/a.js" integrity="sha384-abc" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <script
    ///   src="https://cdn.example.com/a.js"
    ///   integrity="sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU="
    /// />;
    /// ```
    NoInvalidSriIntegrity,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Disallow a malformed `integrity` value.",
);

/// One token of an `integrity` value with a digest that the browser can use.
///
/// The original decodes nothing. It accepts each count of characters that stands for the right
/// number of bytes, and padding only if it fills up the last group of four.
static VALID_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    js_regex(
        r"^(?:sha256-[A-Za-z0-9+/_-]{43}=?|sha384-[A-Za-z0-9+/_-]{64,65}|sha512-[A-Za-z0-9+/_-]{86}(?:==)?)(?:\?[^\s]*)?$",
    )
});

/// Reports `text` at `span` unless every token in it is a usable digest.
fn check(text: &str, span: Span, ctx: &LintContext<'_>) {
    let mut tokens =
        text.split([' ', '\t', '\n', '\u{C}', '\r']).filter(|token| !token.is_empty()).peekable();
    if tokens.peek().is_some() && tokens.all(|token| VALID_TOKEN.is_match(token)) {
        return;
    }
    ctx.diagnostic(
        OxcDiagnostic::warn("🔒 CWE-353 OWASP:A08-Software CVSS:5.3 | This integrity value is not a valid sha256, sha384 or sha512 digest. Browsers ignore a token they cannot parse, so the resource loads with no integrity check at all. | MEDIUM\n   Fix: Regenerate it: openssl dgst -sha384 -binary FILE | openssl base64 -A, then prefix sha384-. | https://developer.mozilla.org/en-US/docs/Web/Security/Subresource_Integrity")
            .with_label(span),
    );
}

/// [`check`] for a value that only counts when the code writes it out.
fn check_expression(expression: &Expression<'_>, ctx: &LintContext<'_>) {
    let expression = expression.without_parentheses();
    if let Some(text) = static_string(expression) {
        check(&text, expression.span(), ctx);
    }
}

impl Rule for NoInvalidSriIntegrity {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::JSXOpeningElement(element) => {
                let JSXElementName::Identifier(tag) = &element.name else { return };
                if !matches!(tag.name.as_str(), "script" | "link") {
                    return;
                }
                for item in &element.attributes {
                    let JSXAttributeItem::Attribute(attribute) = item else { continue };
                    if !matches!(&attribute.name, JSXAttributeName::Identifier(name) if name.name == "integrity")
                    {
                        continue;
                    }
                    match &attribute.value {
                        Some(JSXAttributeValue::StringLiteral(literal)) => {
                            check(&jsx_attribute_text(literal, ctx), literal.span, ctx);
                        }
                        Some(JSXAttributeValue::ExpressionContainer(container)) => {
                            if let Some(expression) = container.expression.as_expression() {
                                check_expression(expression, ctx);
                            }
                        }
                        _ => {}
                    }
                }
            }
            AstKind::AssignmentExpression(assignment) => {
                if assignment.operator == AssignmentOperator::Assign
                    && Member::of_target(&assignment.left)
                        .and_then(|member| member.property_name())
                        .is_some_and(|name| name == "integrity")
                {
                    check_expression(&assignment.right, ctx);
                }
            }
            AstKind::CallExpression(call) => {
                let is_set_attribute = Member::of(&call.callee)
                    .and_then(|member| member.property_name())
                    .is_some_and(|name| name == "setAttribute");
                let is_integrity = || {
                    call.arguments
                        .first()
                        .and_then(Argument::as_expression)
                        .and_then(static_string)
                        .is_some_and(|name| name.cow_to_lowercase() == "integrity")
                };
                if is_set_attribute
                    && is_integrity()
                    && let Some(value) = call.arguments.get(1).and_then(Argument::as_expression)
                {
                    check_expression(value, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoInvalidSriIntegrity>();
}
