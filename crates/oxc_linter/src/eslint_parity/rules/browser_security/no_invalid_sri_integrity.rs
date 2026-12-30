use cow_utils::CowUtils;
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
        browser_security_b::{Member, static_string},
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

/// Whether one token of an `integrity` value is a digest the browser can use.
///
/// Reads `^(sha256|sha384|sha512)-([A-Za-z0-9+/_-]+)(={0,2})(\?\S*)?$`.
fn is_valid_token(token: &str) -> bool {
    // Options after `?` hold no white space, and `split` removed all of it but the rare kinds
    let (digest, options) = match token.split_once('?') {
        Some((digest, options)) => (digest, options),
        None => (token, ""),
    };
    if options.contains(crate::eslint_parity::source_code::is_whitespace) {
        return false;
    }
    let Some((algorithm, rest)) = digest.split_once('-') else { return false };
    let bytes = match algorithm {
        "sha256" => 32,
        "sha384" => 48,
        "sha512" => 64,
        _ => return false,
    };
    let body = rest.trim_end_matches('=');
    let padding = rest.len() - body.len();
    let is_body = !body.is_empty()
        && body.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"+/_-".contains(&byte));
    is_body
        && padding <= 2
        && (padding == 0 || rest.len().is_multiple_of(4))
        && body.len() * 3 / 4 == bytes
}

/// Reports `text` at `span` unless every token in it is a usable digest.
fn check(text: &str, span: Span, ctx: &LintContext<'_>) {
    let mut tokens =
        text.split([' ', '\t', '\n', '\u{C}', '\r']).filter(|token| !token.is_empty()).peekable();
    if tokens.peek().is_some() && tokens.all(is_valid_token) {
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
