use oxc_ast::{
    AstKind,
    ast::{ArrowFunctionBody, CallExpression, Expression, JSXElement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        laststance_react_next::{
            estree_parent, find_jsx_attribute, return_arguments, static_callee,
        },
        variables::scope_of,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoMissingKey;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a `key` on the elements of an array, and on what a `map` or `Array.from`
    /// callback returns.
    ///
    /// ### Why is this bad?
    ///
    /// Without a `key` React matches list items by position, so state moves to the wrong item.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// items.map((item) => <li>{item.name}</li>);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// items.map((item) => <li key={item.id}>{item.name}</li>);
    /// ```
    NoMissingKey,
    laststance_react_next,
    correctness,
    version = "1.100.0",
    short_description = "Require a `key` for elements in list rendering.",
);

impl Rule for NoMissingKey {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ArrayExpression(array) if !in_to_array(node, ctx) => {
                for element in &array.elements {
                    let Some(Expression::JSXElement(element)) =
                        element.as_expression().map(Expression::without_parentheses)
                    else {
                        continue;
                    };
                    check_element(element, ctx);
                }
            }
            AstKind::CallExpression(call) if !is_to_array(call) && !in_to_array(node, ctx) => {
                let Some(member) = static_callee(&call.callee) else { return };
                let callback = if member.property.name == "map" {
                    0
                } else if member.property.name == "from"
                    && matches!(member.object.without_parentheses(), Expression::Identifier(object) if object.name == "Array")
                {
                    1
                } else {
                    return;
                };
                let Some(callback) =
                    call.arguments.get(callback).and_then(|argument| argument.as_expression())
                else {
                    return;
                };
                match callback.without_parentheses() {
                    Expression::ArrowFunctionExpression(arrow) => match &arrow.body {
                        ArrowFunctionBody::FunctionBody(body) => {
                            for argument in return_arguments(body) {
                                check_returned(argument, ctx);
                            }
                        }
                        body => {
                            if let Some(body) = body.as_expression() {
                                check_returned(body, ctx);
                            }
                        }
                    },
                    Expression::FunctionExpression(function) => {
                        for argument in function.body.iter().flat_map(|body| return_arguments(body))
                        {
                            check_returned(argument, ctx);
                        }
                    }
                    _ => {}
                }
            }
            AstKind::JSXFragment(fragment) => {
                let (parent, _) = estree_parent(node.id(), ctx);
                if matches!(ctx.nodes().kind(parent), AstKind::ArrayExpression(_))
                    && !in_to_array(node, ctx)
                {
                    report_fragment(fragment.span, ctx);
                }
            }
            _ => {}
        }
    }
}

/// `Children.toArray(...)` and `React.Children.toArray(...)`, which set the keys themselves.
fn is_to_array(call: &CallExpression<'_>) -> bool {
    let Some(member) = static_callee(&call.callee) else { return false };
    member.property.name == "toArray"
        && match member.object.without_parentheses() {
            Expression::Identifier(object) => object.name == "Children",
            Expression::StaticMemberExpression(object) => {
                object.property.name == "Children"
                    && matches!(object.object.without_parentheses(), Expression::Identifier(react) if react.name == "React")
            }
            _ => false,
        }
}

fn in_to_array(node: &AstNode<'_>, ctx: &LintContext<'_>) -> bool {
    ctx.nodes().ancestors(node.id()).any(
        |ancestor| matches!(ancestor.kind(), AstKind::CallExpression(call) if is_to_array(call)),
    )
}

/// `checkExpression`: looks through `?:`, `&&`, `||` and `??` for elements.
fn check_returned<'a>(expression: &Expression<'a>, ctx: &LintContext<'a>) {
    match expression.without_parentheses() {
        Expression::ConditionalExpression(conditional) => {
            check_returned(&conditional.consequent, ctx);
            check_returned(&conditional.alternate, ctx);
        }
        Expression::LogicalExpression(logical) => {
            check_returned(&logical.left, ctx);
            check_returned(&logical.right, ctx);
        }
        Expression::JSXElement(element) => check_element(element, ctx),
        Expression::JSXFragment(fragment) => report_fragment(fragment.span, ctx),
        _ => {}
    }
}

fn check_element<'a>(element: &JSXElement<'a>, ctx: &LintContext<'a>) {
    let scope = scope_of(element.node_id.get(), ctx);
    if find_jsx_attribute(&element.opening_element, "key", scope, ctx).is_none() {
        ctx.diagnostic(
            OxcDiagnostic::warn("Missing 'key' for element when rendering list.")
                .with_label(element.span),
        );
    }
}

fn report_fragment(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(
            "Use fragment component instead of '<>' because it does not support `key`.",
        )
        .with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMissingKey>();
}
