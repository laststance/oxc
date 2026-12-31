use oxc_ast::{
    AstKind,
    ast::{AssignmentOperator, BinaryOperator, CallExpression, Expression, UnaryOperator},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};
use oxc_type_aware::{
    ast::SymbolFlags,
    checker::{LiteralValue, Type, TypeFlags},
    core::P,
};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        ts_api_utils::{is_symbol_flag_set, is_type_flag_set, union_constituents},
        typescript::{
            argument_node, assignment_target_node, constrained_type_at, constrained_type_of,
            unparenthesized,
        },
        typescript_wrapping_fixer::{inner_code, wrap_node},
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnnecessaryTypeConversion;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows turning a value into the type that it already has.
    ///
    /// ### Why is this bad?
    ///
    /// A reader takes it as a sign that the value can have another type.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// String('123');
    /// !!true;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// String(123);
    /// !!0;
    /// ```
    NoUnnecessaryTypeConversion,
    typescript,
    suspicious,
    suggestion,
    tokens,
    types,
    version = "1.100.0",
    short_description =
        "Disallow conversion idioms when they do not change the type or value of the expression.",
);

/// A conversion that does nothing.
struct Conversion<'a> {
    /// The whole expression that converts.
    node: AstKind<'a>,
    /// The value in it.
    inner: AstKind<'a>,
    span: Span,
    ty: &'static str,
    violation: String,
}

impl Rule for NoUnnecessaryTypeConversion {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let types = ctx.types();
        match node.kind() {
            AstKind::AssignmentExpression(it) if it.operator == AssignmentOperator::Addition => {
                let left = assignment_target_node(&it.left);
                if is_empty_string(&it.right)
                    && has_only(types.type_at(left), TypeFlags::StringLike)
                {
                    let conversion = Conversion {
                        node: node.kind(),
                        inner: left,
                        span: it.span,
                        ty: "string",
                        violation: "Concatenating a string with ''".to_string(),
                    };
                    let parent = estree_nodes::parent(node.id(), ctx).kind();
                    let statement = match parent {
                        AstKind::ExpressionStatement(it) => Some(it.span),
                        _ => None,
                    };
                    report(&conversion, statement, ctx);
                }
            }
            AstKind::BinaryExpression(it) if it.operator == BinaryOperator::Addition => {
                let (left, right) = (unparenthesized(&it.left), unparenthesized(&it.right));
                let is_text =
                    |side: &'a Expression<'a>| has_only(types.type_of(side), TypeFlags::StringLike);
                let (inner, span, violation) = if is_empty_string(right) && is_text(left) {
                    let span = Span::new(left.span().end, it.span.end);
                    (left, span, "Concatenating a string with ''")
                } else if is_empty_string(left) && is_text(right) {
                    let span = Span::new(it.span.start, right.span().start);
                    (right, span, "Concatenating '' with a string")
                } else {
                    return;
                };
                let conversion = Conversion {
                    node: node.kind(),
                    inner: AstKind::from_expression(inner),
                    span,
                    ty: "string",
                    violation: violation.to_string(),
                };
                report(&conversion, None, ctx);
            }
            AstKind::CallExpression(call) => {
                check_function(node, call, ctx);
                check_to_string(node.kind(), call, ctx);
            }
            AstKind::UnaryExpression(unary) => {
                check_unary(node.id(), node.kind(), unary.operator, &unary.argument, ctx);
            }
            _ => {}
        }
    }
}

fn is_empty_string(expression: &Expression<'_>) -> bool {
    matches!(unparenthesized(expression), Expression::StringLiteral(it) if it.value.is_empty())
}

fn has_only(ty: P<Type>, flags: TypeFlags) -> bool {
    union_constituents(&ty).iter().all(|part| is_type_flag_set(*part, flags))
}

/// Checks `String(text)` and the like.
fn check_function<'a>(node: &AstNode<'a>, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
    let Expression::Identifier(callee) = unparenthesized(&call.callee) else { return };
    let (ty, flags) = match callee.name.as_str() {
        "BigInt" => ("bigint", TypeFlags::BigIntLike),
        "Boolean" => ("boolean", TypeFlags::BooleanLike),
        "Number" => ("number", TypeFlags::NumberLike),
        "String" => ("string", TypeFlags::StringLike),
        _ => return,
    };
    let Some(argument) = call.arguments.first().map(argument_node) else { return };
    let scopes = ctx.scope_manager();
    let is_declared = scopes
        .variable_by_name(scopes.scope_of(node.id(), ctx), callee.name.as_str())
        .is_some_and(|variable| !scopes.variables[variable].defs.is_empty());
    if is_declared || !has_only(constrained_type_at(ctx.types(), argument), flags) {
        return;
    }
    let conversion = Conversion {
        node: node.kind(),
        inner: argument,
        span: callee.span,
        ty,
        violation: format!("Passing a {ty} to {}()", callee.name),
    };
    report(&conversion, None, ctx);
}

/// Checks `text.toString()`.
fn check_to_string<'a>(node: AstKind<'a>, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
    let (object, property) = match unparenthesized(&call.callee) {
        Expression::StaticMemberExpression(it) => {
            (&it.object, (it.property.name.as_str(), it.property.span))
        }
        // The original does not ask whether the name is in `[…]`
        Expression::ComputedMemberExpression(it) => match unparenthesized(&it.expression) {
            Expression::Identifier(name) => (&it.object, (name.name.as_str(), name.span)),
            _ => return,
        },
        _ => return,
    };
    if property.0 != "toString" {
        return;
    }
    let ty = constrained_type_of(ctx.types(), object);
    let is_member =
        ty.symbol().is_some_and(|symbol| is_symbol_flag_set(symbol, SymbolFlags::EnumMember));
    if is_member
        || is_type_flag_set(ty, TypeFlags::EnumLike)
        || !has_only(ty, TypeFlags::StringLike)
    {
        return;
    }
    let conversion = Conversion {
        node,
        inner: AstKind::from_expression(unparenthesized(object)),
        span: Span::new(property.1.start, call.span.end),
        ty: "string",
        violation: "Calling a string's .toString() method".to_string(),
    };
    report(&conversion, None, ctx);
}

/// Checks `+number`, `!!boolean` and `~~integer`.
fn check_unary<'a>(
    id: NodeId,
    node: AstKind<'a>,
    operator: UnaryOperator,
    argument: &'a Expression<'a>,
    ctx: &LintContext<'a>,
) {
    let (ty, violation) = match operator {
        UnaryOperator::UnaryPlus => ("number", "Using the unary + operator on a number"),
        UnaryOperator::LogicalNot => ("boolean", "Using !! on a boolean"),
        UnaryOperator::BitwiseNot => ("number", "Using ~~ on an integer"),
        _ => return,
    };
    let outer = if operator == UnaryOperator::UnaryPlus {
        node
    } else {
        let parent = estree_nodes::parent(id, ctx).kind();
        if !matches!(parent, AstKind::UnaryExpression(it) if it.operator == operator) {
            return;
        }
        parent
    };
    let value = ctx.types().type_of(argument);
    let does_nothing = match operator {
        UnaryOperator::UnaryPlus => has_only(value, TypeFlags::NumberLike),
        UnaryOperator::LogicalNot => has_only(value, TypeFlags::BooleanLike),
        _ => union_constituents(&value).iter().all(|part| {
            is_type_flag_set(*part, TypeFlags::NumberLiteral)
                && matches!(part.as_literal_type().value(), Some(LiteralValue::Number(number))
                    if number.0.is_finite() && number.0.fract() == 0.0)
        }),
    };
    if does_nothing {
        let conversion = Conversion {
            node: outer,
            inner: AstKind::from_expression(unparenthesized(argument)),
            // Up to the operator in front of the value
            span: Span::new(outer.span().start, node.span().start + 1),
            ty,
            violation: violation.to_string(),
        };
        report(&conversion, None, ctx);
    }
}

/// @param `statement` - The whole statement, if it does nothing without the conversion.
fn report<'a>(conversion: &Conversion<'a>, statement: Option<Span>, ctx: &LintContext<'a>) {
    let Conversion { node, inner, span, ty, violation } = conversion;
    let message = format!("{violation} does not change the type or value of the {ty}.");
    let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
    let remove = match statement {
        Some(statement) => fixer.delete_range(statement),
        None => fixer.replace(node.span(), inner_code(*node, *inner, ctx)),
    };
    let satisfies = wrap_node(*node, *inner, ctx, |code| format!("{code} satisfies {ty}"));
    ctx.diagnostic_with_suggestions(
        OxcDiagnostic::warn(message).with_label(*span),
        [
            remove.with_message("Remove the type conversion."),
            fixer
                .replace(node.span(), satisfies)
                .with_message(format!("Instead, assert that the value satisfies the {ty} type.")),
        ],
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnnecessaryTypeConversion>();
}
