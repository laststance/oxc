use cow_utils::CowUtils;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        browser_security_a::{Member, identifier, static_string},
        js_text::literal_value,
    },
    rule::Rule,
};

const MESSAGE: &str = "🔒 CWE-79 OWASP:A05-Injection CVSS:6.1 | A javascript: URL runs script when it is followed. It is blocked by any Content-Security-Policy without unsafe-inline, so it also breaks the day the policy is tightened. | MEDIUM [SOC2,PCI-DSS,GDPR,ISO27001]\n   Fix: Use an event handler (onClick) or a <button>, and keep href for real navigation. | https://developer.mozilla.org/en-US/docs/Web/Security/Practical_implementation_guides/CSP";

#[derive(Debug, Default, Clone)]
pub struct NoJavascriptUrl;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `javascript:` URLs.
    ///
    /// ### Why is this bad?
    ///
    /// Following one runs script, and a Content Security Policy without `'unsafe-inline'` blocks
    /// it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <a href="javascript:void(0)">Open</a>;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <button onClick={open}>Open</button>;
    /// ```
    NoJavascriptUrl,
    browser_security,
    restriction,
    version = "1.100.0",
    short_description = "Disallow `javascript:` URLs.",
);

impl Rule for NoJavascriptUrl {
    fn run_once(&self, ctx: &LintContext<'_>) {
        for node in ctx.nodes().iter() {
            match node.kind() {
                AstKind::JSXAttribute(attribute) => check_attribute(ctx, attribute),
                AstKind::AssignmentExpression(assignment) => check_assignment(ctx, assignment),
                AstKind::CallExpression(call) => check_call(ctx, call),
                _ => {}
            }
        }
    }
}

/// Whether the attribute or property name takes a URL. JSX attribute names are compared lowercase.
fn is_url_attribute(name: &str) -> bool {
    matches!(
        name.cow_to_lowercase().as_ref(),
        "href" | "src" | "action" | "formaction" | "to" | "xlinkhref" | "xlink:href"
    )
}

fn is_javascript_url(value: &str) -> bool {
    // Browsers skip leading controls and spaces, and tabs or line breaks anywhere
    let mut cleaned = value
        .trim_start_matches(|char| char <= ' ')
        .chars()
        .filter(|char| !matches!(char, '\t' | '\n' | '\r'));
    "javascript:"
        .chars()
        .all(|wanted| cleaned.next().is_some_and(|char| char.eq_ignore_ascii_case(&wanted)))
}

fn check<'a>(ctx: &LintContext<'a>, expression: &'a Expression<'a>) {
    let expression = expression.without_parentheses();
    if static_string(expression).is_some_and(|text| is_javascript_url(&text)) {
        ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(expression.span()));
    }
}

fn check_argument<'a>(ctx: &LintContext<'a>, call: &'a CallExpression<'a>, index: usize) {
    if let Some(argument) = call.arguments.get(index).and_then(Argument::as_expression) {
        check(ctx, argument);
    }
}

fn check_attribute<'a>(ctx: &LintContext<'a>, attribute: &'a JSXAttribute<'a>) {
    let name = match &attribute.name {
        JSXAttributeName::Identifier(name) => name.name.to_string(),
        JSXAttributeName::NamespacedName(name) => {
            format!("{}:{}", name.namespace.name, name.name.name)
        }
    };
    if !is_url_attribute(&name) {
        return;
    }
    match &attribute.value {
        Some(JSXAttributeValue::ExpressionContainer(container)) => {
            if let Some(expression) = container.expression.as_expression() {
                check(ctx, expression);
            }
        }
        Some(JSXAttributeValue::StringLiteral(literal)) => {
            if is_javascript_url(&literal_value(literal, ctx)) {
                ctx.diagnostic(OxcDiagnostic::warn(MESSAGE).with_label(literal.span));
            }
        }
        _ => {}
    }
}

fn check_assignment<'a>(ctx: &LintContext<'a>, assignment: &'a AssignmentExpression<'a>) {
    if assignment.operator != AssignmentOperator::Assign {
        return;
    }
    let is_url = match &assignment.left {
        AssignmentTarget::AssignmentTargetIdentifier(name) => name.name == "location",
        left => Member::of_target(left).is_some_and(|member| {
            member.is_named_one_of(&["href", "src", "action", "formAction", "location"])
        }),
    };
    if is_url {
        check(ctx, &assignment.right);
    }
}

fn check_call<'a>(ctx: &LintContext<'a>, call: &'a CallExpression<'a>) {
    let Some(callee) = Member::of(&call.callee) else {
        if identifier(&call.callee).is_some_and(|callee| callee.name == "open") {
            check_argument(ctx, call, 0);
        }
        return;
    };
    let Some(method) = callee.property_name() else { return };
    let is_location = || {
        identifier(callee.object).is_some_and(|object| object.name == "location")
            || Member::of(callee.object).is_some_and(|object| object.is_named_one_of(&["location"]))
    };
    match method.as_ref() {
        "setAttribute" => {
            let name =
                call.arguments.first().and_then(Argument::as_expression).and_then(static_string);
            if name.is_some_and(|name| is_url_attribute(&name)) {
                check_argument(ctx, call, 1);
            }
        }
        "assign" | "replace" if is_location() => check_argument(ctx, call, 0),
        "open"
            if identifier(callee.object).is_some_and(|object| {
                matches!(object.name.as_str(), "window" | "self" | "globalThis" | "top" | "parent")
            }) =>
        {
            check_argument(ctx, call, 0);
        }
        _ => {}
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoJavascriptUrl>();
}
