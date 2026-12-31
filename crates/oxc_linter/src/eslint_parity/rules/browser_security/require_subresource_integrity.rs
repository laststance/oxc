use std::borrow::Cow;

use cow_utils::CowUtils;
use rustc_hash::FxHashMap;

use oxc_ast::{
    AstKind,
    ast::{
        Argument, BindingPattern, Expression, JSXAttributeItem, JSXAttributeName,
        JSXAttributeValue, JSXElementName, JSXOpeningElement,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;
use oxc_syntax::operator::AssignmentOperator;

use crate::{
    context::{ContextHost, LintContext},
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            browser_security::{Member, is_test_file, static_string},
            estree_nodes::identifier_name,
            js_text::{js_trim, jsx_attribute_text},
            scope_manager::VariableIndex,
            variables::declared_variable,
        },
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireSubresourceIntegrity;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `integrity` on a script or stylesheet that comes from another origin.
    ///
    /// ### Why is this bad?
    ///
    /// Without it, whoever controls that host changes what the page runs, and nothing notices.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// <script src="https://cdn.example.com/a.js" />;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// <script src="/a.js" />;
    /// ```
    RequireSubresourceIntegrity,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Require `integrity` on a script or stylesheet from another origin.",
);

/// An element that `document.createElement` made and this file still configures.
struct Element {
    is_script: bool,
    /// Where the URL was set, which is where the report goes.
    load: Option<Span>,
    url: Option<String>,
    stylesheet: bool,
    /// It has `integrity`, or left this file's view.
    settled: bool,
}

/// Whether the URL names another host over HTTPS or without a scheme.
fn is_cross_origin(url: &str) -> bool {
    // `^(?:https:)?//([^/?#:]+)`, ignoring case
    let url = js_trim(url);
    let rest = match url.get(..6) {
        Some(scheme) if scheme.eq_ignore_ascii_case("https:") => &url[6..],
        _ => url,
    };
    let Some(rest) = rest.strip_prefix("//") else { return false };
    let host = rest.split(['/', '?', '#', ':']).next().unwrap_or_default().cow_to_lowercase();
    !host.is_empty() && !matches!(&*host, "localhost" | "127.0.0.1" | "[::1]")
}

/// Whether a `rel` value lists `stylesheet`.
fn is_stylesheet(rel: &str) -> bool {
    rel.cow_to_lowercase().split(is_whitespace).any(|word| word == "stylesheet")
}

fn report(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn("🔒 CWE-353 OWASP:A08-Software CVSS:5.3 | This script or stylesheet comes from another origin with no integrity attribute, so a compromised host changes what your page runs without anyone noticing. | MEDIUM\n   Fix: Add integrity=\"sha384-…\" and crossorigin=\"anonymous\" (openssl dgst -sha384 -binary FILE | openssl base64 -A), or host the file yourself. | https://developer.mozilla.org/en-US/docs/Web/Security/Subresource_Integrity")
            .with_label(span),
    );
}

/// The text of an attribute value that the code writes out.
fn written_value<'a>(
    value: Option<&'a JSXAttributeValue<'a>>,
    ctx: &LintContext<'_>,
) -> Option<Cow<'a, str>> {
    match value? {
        JSXAttributeValue::StringLiteral(literal) => Some(jsx_attribute_text(literal, ctx)),
        JSXAttributeValue::ExpressionContainer(container) => {
            static_string(container.expression.as_expression()?)
        }
        _ => None,
    }
}

/// Reports a `<script>` or stylesheet `<link>` in JSX that has no `integrity`.
fn check_element(element: &JSXOpeningElement<'_>, ctx: &LintContext<'_>) {
    let JSXElementName::Identifier(tag) = &element.name else { return };
    let tag = tag.name.as_str();
    if !matches!(tag, "script" | "link") {
        return;
    }
    let mut attributes = FxHashMap::default();
    for item in &element.attributes {
        // A spread may carry anything
        let JSXAttributeItem::Attribute(attribute) = item else { return };
        if let JSXAttributeName::Identifier(name) = &attribute.name {
            attributes.insert(name.name.as_str(), attribute.value.as_ref());
        }
    }
    let value_of = |name| written_value(attributes.get(name).copied().flatten(), ctx);
    if attributes.contains_key("integrity") {
        return;
    }
    if !value_of(if tag == "script" { "src" } else { "href" })
        .is_some_and(|url| is_cross_origin(&url))
    {
        return;
    }
    if tag == "link" && !value_of("rel").is_some_and(|rel| is_stylesheet(&rel)) {
        return;
    }
    report(element.span, ctx);
}

/// The elements that `createElement` returned, by the variable that holds each.
#[derive(Default)]
struct Elements {
    /// In the order they appeared.
    list: Vec<Element>,
    by_variable: FxHashMap<VariableIndex, usize>,
}

impl Elements {
    /// The element that the expression names, if it names one.
    fn find(&self, expression: &Expression<'_>, ctx: &LintContext<'_>) -> Option<usize> {
        let Expression::Identifier(identifier) = expression.without_parentheses() else {
            return None;
        };
        self.by_variable.get(&declared_variable(identifier, ctx)?).copied()
    }

    fn set_property(
        &mut self,
        element: usize,
        name: &str,
        value: Option<&Expression<'_>>,
        at: Span,
    ) {
        let element = &mut self.list[element];
        let text = value.and_then(static_string);
        match name {
            "integrity" => element.settled = true,
            "rel" => element.stylesheet = text.is_some_and(|rel| is_stylesheet(&rel)),
            "src" if element.is_script => {
                (element.load, element.url) = (Some(at), text.map(Into::into));
            }
            "href" if !element.is_script => {
                (element.load, element.url) = (Some(at), text.map(Into::into));
            }
            _ => {}
        }
    }
}

impl Rule for RequireSubresourceIntegrity {
    fn should_run(&self, ctx: &ContextHost) -> bool {
        !is_test_file(ctx.file_path(), ctx.cwd())
    }

    // One pass in source order, because a later line decides about an earlier element
    fn run_once(&self, ctx: &LintContext) {
        let mut elements = Elements::default();
        for node in ctx.nodes() {
            match node.kind() {
                AstKind::JSXOpeningElement(element) => check_element(element, ctx),
                AstKind::VariableDeclarator(declarator) => {
                    let BindingPattern::BindingIdentifier(_) = &declarator.id else { continue };
                    let Some(Expression::CallExpression(call)) =
                        declarator.init.as_ref().map(Expression::without_parentheses)
                    else {
                        continue;
                    };
                    let is_create = Member::of(&call.callee).is_some_and(|callee| {
                        identifier_name(callee.object) == Some("document")
                            && callee.property_name().is_some_and(|name| name == "createElement")
                    });
                    let tag = call
                        .arguments
                        .first()
                        .and_then(Argument::as_expression)
                        .and_then(static_string)
                        .map(|tag| tag.cow_to_lowercase().into_owned());
                    let is_script = match tag.as_deref() {
                        Some("script") => true,
                        Some("link") => false,
                        _ => continue,
                    };
                    if !is_create {
                        continue;
                    }
                    let element = Element {
                        is_script,
                        load: None,
                        url: None,
                        stylesheet: false,
                        settled: false,
                    };
                    let variables = ctx.scope_manager().declared_variables(declarator.node_id());
                    let Some(variable) = variables.first() else { continue };
                    // A second `createElement` for a variable replaces what was known about it
                    if let Some(&index) = elements.by_variable.get(variable) {
                        elements.list[index] = element;
                    } else {
                        elements.by_variable.insert(*variable, elements.list.len());
                        elements.list.push(element);
                    }
                }
                AstKind::AssignmentExpression(assignment) => {
                    if assignment.operator != AssignmentOperator::Assign {
                        continue;
                    }
                    let Some(member) = Member::of_target(&assignment.left) else { continue };
                    if let (Some(element), Some(name)) =
                        (elements.find(member.object, ctx), member.property_name())
                    {
                        let value = assignment.right.without_parentheses();
                        elements.set_property(element, &name, Some(value), assignment.span);
                    }
                }
                AstKind::CallExpression(call) => {
                    if let Some(callee) = Member::of(&call.callee) {
                        let method = callee.property_name();
                        if let Some(receiver) = elements.find(callee.object, ctx) {
                            let name = call
                                .arguments
                                .first()
                                .and_then(Argument::as_expression)
                                .and_then(static_string);
                            if method.is_some_and(|method| method == "setAttribute")
                                && let Some(name) = name
                            {
                                let value = call.arguments.get(1).and_then(Argument::as_expression);
                                elements.set_property(
                                    receiver,
                                    &name.cow_to_lowercase(),
                                    value,
                                    call.span,
                                );
                            }
                            continue;
                        }
                        // Adding the element to the page is how it loads, not how it gets away
                        if method.is_some_and(|method| {
                            matches!(
                                method.as_ref(),
                                "appendChild"
                                    | "append"
                                    | "prepend"
                                    | "insertBefore"
                                    | "insertAdjacentElement"
                                    | "replaceWith"
                                    | "before"
                                    | "after"
                            )
                        }) {
                            continue;
                        }
                    }
                    for argument in call.arguments.iter().filter_map(Argument::as_expression) {
                        if let Some(element) = elements.find(argument, ctx) {
                            elements.list[element].settled = true;
                        }
                    }
                }
                _ => {}
            }
        }
        for element in &elements.list {
            if let Some(load) = element.load
                && !element.settled
                && element.url.as_deref().is_some_and(is_cross_origin)
                && (element.is_script || element.stylesheet)
            {
                report(load, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireSubresourceIntegrity>();
}
