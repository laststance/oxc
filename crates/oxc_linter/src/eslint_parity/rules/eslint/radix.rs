use schemars::JsonSchema;

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::static_string_value,
        eslint_a::is_global_reference,
        estree_nodes::{is_expression, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct Radix;

/// The option of the original. It is deprecated and changes nothing.
#[derive(JsonSchema)]
#[serde(rename_all = "kebab-case")]
#[expect(dead_code, reason = "only describes the schema")]
pub enum RadixMode {
    Always,
    AsNeeded,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires the radix argument of `parseInt()` and `Number.parseInt()`.
    ///
    /// ### Why is this bad?
    ///
    /// Without a radix, a string like `"0x10"` is read as hexadecimal. A radix outside of 2 to 36
    /// makes the call give `NaN`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var num = parseInt("071");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var num = parseInt("071", 10);
    /// ```
    Radix,
    eslint,
    pedantic,
    tokens,
    suggestion,
    config = RadixMode,
    version = "1.100.0",
    short_description = "Enforce the consistent use of the radix argument when using `parseInt()`.",
);

/// The call that has this node as its callee.
///
/// @param `node` - An identifier, a member expression or an optional chain.
fn call_of<'c, 'a>(node: &AstNode<'a>, ctx: &'c LintContext<'a>) -> Option<&'c CallExpression<'a>> {
    match parent(node.id(), ctx).kind() {
        AstKind::CallExpression(call) if is_expression(&call.callee, node.id()) => Some(call),
        _ => None,
    }
}

/// The call of `parseInt` in `Number.parseInt(…)`, where `object` is the `Number`.
fn call_of_member<'c, 'a>(
    object: &AstNode<'a>,
    ctx: &'c LintContext<'a>,
) -> Option<&'c CallExpression<'a>> {
    let mut callee = parent(object.id(), ctx);
    let (member_object, name) = match callee.kind() {
        AstKind::StaticMemberExpression(member) => {
            (&member.object, Some(member.property.name.to_string()))
        }
        AstKind::ComputedMemberExpression(member) => {
            (&member.object, static_string_value(&member.expression))
        }
        _ => return None,
    };
    if !is_expression(member_object, object.id()) || name.as_deref() != Some("parseInt") {
        return None;
    }
    // `(Number?.parseInt)(…)` calls the whole chain
    let around = parent(callee.id(), ctx);
    if matches!(around.kind(), AstKind::ChainExpression(_)) {
        callee = around;
    }
    call_of(callee, ctx)
}

/// Whether the radix is not clearly wrong.
fn is_valid_radix<'a>(radix: &Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let is_in_range = |value: f64| value.fract() == 0.0 && (2.0..=36.0).contains(&value);
    match radix.without_parentheses() {
        Expression::NumericLiteral(literal) => is_in_range(literal.value),
        Expression::UnaryExpression(unary)
            if matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus
            ) =>
        {
            let Expression::NumericLiteral(literal) = unary.argument.without_parentheses() else {
                return true;
            };
            let sign = if unary.operator == UnaryOperator::UnaryNegation { -1.0 } else { 1.0 };
            is_in_range(sign * literal.value)
        }
        Expression::StringLiteral(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_) => false,
        Expression::Identifier(id) => {
            id.name != "undefined"
                || !is_global_reference(ctx.scope_manager(), "undefined", id.node_id())
        }
        _ => true,
    }
}

/// Reports a call of `parseInt` that lacks a usable radix.
fn check_arguments<'a>(call: &CallExpression<'a>, ctx: &LintContext<'a>) {
    // A spread in one of the first two places can hide the radix
    if call.arguments.iter().take(2).any(Argument::is_spread) {
        return;
    }
    match call.arguments.len() {
        0 => ctx.diagnostic(OxcDiagnostic::warn("Missing parameters.").with_label(call.span)),
        1 => ctx.diagnostic_with_suggestion(
            OxcDiagnostic::warn("Missing radix parameter.").with_label(call.span),
            |fixer| {
                let source_code = ctx.source_code();
                let end = call.span.end - 1;
                let has_trailing_comma = source_code
                    .token_before(end)
                    .is_some_and(|token| source_code.value(token) == ",");
                let text = if has_trailing_comma { " 10," } else { ", 10" };
                fixer
                    .insert_text_before_range(Span::empty(end), text)
                    .with_message("Add radix parameter `10` for parsing decimal numbers.")
            },
        ),
        _ => {
            let radix = call.arguments[1].to_expression();
            if !is_valid_radix(radix, ctx) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "Invalid radix parameter, must be an integer between 2 and 36.",
                    )
                    .with_label(call.span),
                );
            }
        }
    }
}

impl Rule for Radix {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::IdentifierReference(id) = node.kind() else { return };
        let call = match id.name.as_str() {
            "parseInt" => call_of(node, ctx),
            "Number" => call_of_member(node, ctx),
            _ => return,
        };
        // Scopes are only needed once the syntax fits
        if let Some(call) = call
            && is_global_reference(ctx.scope_manager(), &id.name, node.id())
        {
            check_arguments(call, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Radix>();
}
