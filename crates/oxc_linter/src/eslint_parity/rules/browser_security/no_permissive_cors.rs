use std::borrow::Cow;

use rustc_hash::FxHashSet;

use oxc_ast::{
    AstKind,
    ast::{Argument, BindingPattern, BindingProperty, Expression, ObjectPropertyKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        browser_security::{Member, estree_ancestors, key_name, static_string},
        browser_security_scope::resolve_initializer,
        browser_security_server::{is_cors_call, reads_request_origin},
        js_text::is_lower_case_of,
        variables::{find_variable, initializer_of, scope_of},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPermissiveCors;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a CORS setting that lets every origin in.
    ///
    /// ### Why is this bad?
    ///
    /// Any site can then read the answers your server gives to its visitors.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// response.setHeader("Access-Control-Allow-Origin", "*");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// response.setHeader("Access-Control-Allow-Origin", "https://example.com");
    /// ```
    NoPermissiveCors,
    browser_security,
    correctness,
    version = "1.100.0",
    short_description = "Disallow overly permissive CORS settings.",
);

const ALLOW_ORIGIN: &str = "access-control-allow-origin";

fn report(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn("🔒 CWE-942 OWASP:A01-Broken CVSS:7.5 | Prevent overly permissive CORS configuration detected - this is a security risk | HIGH\n   Fix: Review and apply secure practices | https://cwe.mitre.org/data/definitions/942.html")
            .with_label(span),
    );
}

/// `foldToString`: a written string, followed through variables.
fn fold_to_string<'a>(
    expression: &'a Expression<'a>,
    ctx: &LintContext<'a>,
    seen: &mut FxHashSet<Span>,
) -> Option<Cow<'a, str>> {
    match expression.without_parentheses() {
        Expression::Identifier(identifier) => {
            let init = resolve_initializer(identifier, ctx)?;
            seen.insert(init.span()).then(|| fold_to_string(init, ctx, seen)).flatten()
        }
        expression => static_string(expression),
    }
}

fn folds_to<'a>(expression: &'a Expression<'a>, text: &str, ctx: &LintContext<'a>) -> bool {
    fold_to_string(expression, ctx, &mut FxHashSet::default()).is_some_and(|value| value == text)
}

fn folds_to_header<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    fold_to_string(expression, ctx, &mut FxHashSet::default())
        .is_some_and(|value| is_lower_case_of(ALLOW_ORIGIN, &value))
}

/// What a property gives: an expression, or in a destructuring pattern the name it declares.
#[derive(Clone, Copy)]
enum Value<'a> {
    Expression(&'a Expression<'a>),
    Binding(&'a BindingPattern<'a>),
    Method,
}

impl<'a> Value<'a> {
    /// The string this value folds to.
    fn fold(self, ctx: &LintContext<'a>) -> Option<Cow<'a, str>> {
        let mut seen = FxHashSet::default();
        match self {
            Self::Expression(expression) => fold_to_string(expression, ctx, &mut seen),
            // The original reads a destructured name as an expression, and follows it
            Self::Binding(BindingPattern::BindingIdentifier(identifier)) => {
                let scope = scope_of(identifier.node_id.get(), ctx);
                let (_, init) = initializer_of(find_variable(&identifier.name, scope, ctx)?, ctx)?;
                seen.insert(init.span());
                fold_to_string(init, ctx, &mut seen)
            }
            _ => None,
        }
    }
}

/// The name and value of a property in an object or an object pattern.
fn object_properties<'a>(kind: AstKind<'a>) -> Vec<(Option<Cow<'a, str>>, Value<'a>)> {
    let of_binding = |property: &'a BindingProperty<'a>| {
        (key_name(&property.key), Value::Binding(&property.value))
    };
    match kind {
        AstKind::ObjectExpression(object) => object
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    Some((key_name(&property.key), Value::Expression(&property.value)))
                }
                ObjectPropertyKind::MethodProperty(property) => {
                    Some((key_name(&property.key), Value::Method))
                }
                ObjectPropertyKind::SpreadProperty(_) => None,
            })
            .collect(),
        AstKind::ObjectPattern(pattern) => pattern.properties.iter().map(of_binding).collect(),
        _ => vec![],
    }
}

/// Reports a header written as an object key, or as a `{ key, value }` entry.
fn check_property<'a>(
    node: &AstNode<'a>,
    key: &'a PropertyKey<'a>,
    value: Value<'a>,
    span: Span,
    ctx: &LintContext<'a>,
) {
    let Some(name) = key_name(key) else { return };
    if is_lower_case_of(ALLOW_ORIGIN, &name) && value.fold(ctx).is_some_and(|value| value == "*") {
        report(span, ctx);
        return;
    }
    if name != "key" || value.fold(ctx).is_none_or(|value| !is_lower_case_of(ALLOW_ORIGIN, &value))
    {
        return;
    }
    let Some(entry) = estree_ancestors(node.id(), ctx).next() else { return };
    let value_property =
        object_properties(entry).into_iter().find(|(name, _)| name.as_deref() == Some("value"));
    if value_property.is_some_and(|(_, value)| value.fold(ctx).is_some_and(|value| value == "*")) {
        report(entry.span(), ctx);
    }
}

impl Rule for NoPermissiveCors {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ObjectProperty(property) => {
                let value = Value::Expression(&property.value);
                check_property(node, &property.key, value, property.span, ctx);
            }
            AstKind::ObjectMethodProperty(property) => {
                check_property(node, &property.key, Value::Method, property.span, ctx);
            }
            AstKind::BindingProperty(property) => {
                let value = Value::Binding(&property.value);
                check_property(node, &property.key, value, property.span, ctx);
            }
            AstKind::CallExpression(call) => {
                let argument =
                    |index: usize| call.arguments.get(index).and_then(Argument::as_expression);
                let sets_header = Member::of(&call.callee)
                    .is_some_and(|callee| callee.is_named_one_of(&["setHeader", "header", "set"]));
                if sets_header
                    && argument(0).is_some_and(|name| folds_to_header(name, ctx))
                    && argument(1).is_some_and(|value| {
                        folds_to(value, "*", ctx) || reads_request_origin(value)
                    })
                {
                    report(call.span, ctx);
                }
                let Some(mut options) = argument(0) else { return };
                if !is_cors_call(call, ctx) {
                    return;
                }
                // The options may sit in a variable
                let mut seen = FxHashSet::default();
                while let Expression::Identifier(identifier) = options.without_parentheses() {
                    let Some(init) = resolve_initializer(identifier, ctx) else {
                        return;
                    };
                    if !seen.insert(init.span()) {
                        return;
                    }
                    options = init;
                }
                let Expression::ObjectExpression(object) = options.without_parentheses() else {
                    return;
                };
                let origin = object.properties.iter().find_map(|property| match property {
                    ObjectPropertyKind::ObjectProperty(property) => {
                        (key_name(&property.key).as_deref() == Some("origin"))
                            .then_some(Some(&property.value))
                    }
                    ObjectPropertyKind::MethodProperty(property) => {
                        (key_name(&property.key).as_deref() == Some("origin")).then_some(None)
                    }
                    ObjectPropertyKind::SpreadProperty(_) => None,
                });
                let Some(Some(origin)) = origin else { return };
                if folds_to(origin, "*", ctx)
                    || matches!(origin.without_parentheses(), Expression::BooleanLiteral(value) if value.value)
                {
                    report(call.span, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPermissiveCors>();
}
