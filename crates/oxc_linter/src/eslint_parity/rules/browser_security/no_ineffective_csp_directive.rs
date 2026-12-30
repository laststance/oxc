use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            browser_security_a::{Member, identifier, static_string},
            js_text::{js_trim, literal_value},
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoIneffectiveCspDirective;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `frame-ancestors`, `report-uri`, `report-to` and `sandbox` in a `<meta>` policy.
    ///
    /// ### Why is this bad?
    ///
    /// Browsers drop them there, so the page lacks the protection that the policy seems to give.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <meta httpEquiv="Content-Security-Policy" content="frame-ancestors 'none'" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <meta httpEquiv="Content-Security-Policy" content="default-src 'self'" />;
    /// ```
    NoIneffectiveCspDirective,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Disallow CSP directives that a `<meta>` policy ignores.",
);

/// An element that code builds with properties or `setAttribute`.
struct Element<'a> {
    name: &'a str,
    /// Whether it was given the policy's `http-equiv`.
    is_policy: bool,
    contents: Vec<&'a Expression<'a>>,
}

impl Rule for NoIneffectiveCspDirective {
    fn run_once(&self, ctx: &LintContext<'_>) {
        // In the order of their first mention, which decides the order of reports at one place
        let mut elements: Vec<Element<'_>> = Vec::new();
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::JSXOpeningElement(element) => check_meta(ctx, element),
                AstKind::AssignmentExpression(assignment) => {
                    if assignment.operator != AssignmentOperator::Assign {
                        continue;
                    }
                    let Some(target) = Member::of_target(&assignment.left) else { continue };
                    let attribute = target.property_name().unwrap_or_default();
                    record(&mut elements, target.object, &attribute, Some(&assignment.right));
                }
                AstKind::CallExpression(call) => {
                    let Some(callee) = Member::of(&call.callee) else { continue };
                    if !callee.is_named_one_of(&["setAttribute"]) {
                        continue;
                    }
                    let argument =
                        |index: usize| call.arguments.get(index).and_then(Argument::as_expression);
                    let attribute = argument(0).and_then(static_string).unwrap_or_default();
                    record(&mut elements, callee.object, &attribute, argument(1));
                }
                _ => {}
            }
        }
        for element in elements.iter().filter(|element| element.is_policy) {
            for content in &element.contents {
                if let Some(policy) = static_string(content) {
                    report(ctx, content.without_parentheses().span(), &policy);
                }
            }
        }
    }
}

fn record<'a>(
    elements: &mut Vec<Element<'a>>,
    object: &'a Expression<'a>,
    attribute: &str,
    value: Option<&'a Expression<'a>>,
) {
    let Some(object) = identifier(object) else { return };
    let attribute = attribute.cow_to_lowercase();
    let is_equiv = matches!(attribute.as_ref(), "httpequiv" | "http-equiv");
    let is_policy =
        is_equiv && value.and_then(static_string).is_some_and(|text| is_policy_name(&text));
    let content = (attribute == "content").then_some(value).flatten();
    if !is_policy && content.is_none() {
        return;
    }
    let name = object.name.as_str();
    let index = elements.iter().position(|element| element.name == name).unwrap_or_else(|| {
        elements.push(Element { name, is_policy: false, contents: Vec::new() });
        elements.len() - 1
    });
    elements[index].is_policy |= is_policy;
    elements[index].contents.extend(content);
}

/// `<meta http-equiv="Content-Security-Policy" content="…">`
fn check_meta<'a>(ctx: &LintContext<'a>, element: &'a JSXOpeningElement<'a>) {
    let JSXElementName::Identifier(tag) = &element.name else { return };
    if tag.name != "meta" {
        return;
    }
    let mut is_policy = false;
    let mut content = None;
    for item in &element.attributes {
        let JSXAttributeItem::Attribute(attribute) = item else { continue };
        let JSXAttributeName::Identifier(name) = &attribute.name else { continue };
        let value = match &attribute.value {
            Some(JSXAttributeValue::StringLiteral(literal)) => {
                Some((literal_value(literal, ctx), literal.span))
            }
            Some(JSXAttributeValue::ExpressionContainer(container)) => {
                container.expression.as_expression().and_then(|expression| {
                    let expression = expression.without_parentheses();
                    Some((static_string(expression)?, expression.span()))
                })
            }
            _ => None,
        };
        match name.name.cow_to_lowercase().as_ref() {
            "http-equiv" | "httpequiv" => {
                is_policy = value.is_some_and(|(text, _)| is_policy_name(&text));
            }
            "content" => content = value,
            _ => {}
        }
    }
    if is_policy && let Some((policy, span)) = content {
        report(ctx, span, &policy);
    }
}

/// `/^content-security-policy(-report-only)?$/i`
fn is_policy_name(text: &str) -> bool {
    text.eq_ignore_ascii_case("content-security-policy")
        || text.eq_ignore_ascii_case("content-security-policy-report-only")
}

/// One report for each directive of the policy that only a header can carry.
fn report(ctx: &LintContext<'_>, span: Span, policy: &str) {
    for segment in policy.split(';') {
        let name = js_trim(segment).split(is_whitespace).next().unwrap_or_default();
        let name = name.cow_to_lowercase();
        if !matches!(name.as_ref(), "frame-ancestors" | "report-uri" | "report-to" | "sandbox") {
            continue;
        }
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "🔒 CWE-693 OWASP:A05-Injection CVSS:5.3 | \"{name}\" is only honoured in the Content-Security-Policy HTTP header. In a <meta> tag the browser drops it, so the page is not protected the way this policy says. | MEDIUM\n   Fix: Send this directive in the HTTP response header and keep the <meta> policy for directives it supports. | https://developer.mozilla.org/en-US/docs/Web/HTTP/Headers/Content-Security-Policy#csp_in_meta_elements"
            ))
            .with_label(span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoIneffectiveCspDirective>();
}
