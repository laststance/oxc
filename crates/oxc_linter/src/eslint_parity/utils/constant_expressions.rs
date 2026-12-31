//! `astUtils.isConstant`: expressions that have the same value whenever they run.

use oxc_ast::ast::{Argument, ArrayExpressionElement, CallExpression, Expression};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use super::ast_utils::is_global_reference;
use crate::context::LintContext;

/// `astUtils.isConstant`: whether an expression has one value, or one truthiness, whatever runs.
///
/// `no-constant-condition` and `no-constant-binary-expression` ask it.
pub fn is_constant(expression: &Expression, in_boolean_position: bool, ctx: &LintContext) -> bool {
    let constant = |expression: &Expression, boolean| is_constant(expression, boolean, ctx);
    match expression.without_parentheses() {
        Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::ObjectExpression(_) => true,
        Expression::TemplateLiteral(template) => {
            (in_boolean_position
                && template
                    .quasis
                    .iter()
                    .any(|quasi| quasi.value.cooked.is_some_and(|cooked| !cooked.is_empty())))
                || template.expressions.iter().all(|expression| constant(expression, false))
        }
        Expression::ArrayExpression(array) => {
            in_boolean_position
                || array.elements.iter().all(|element| match element {
                    ArrayExpressionElement::Elision(_) => true,
                    ArrayExpressionElement::SpreadElement(spread) => {
                        constant(&spread.argument, false)
                    }
                    element => constant(element.to_expression(), false),
                })
        }
        Expression::UnaryExpression(unary) => match unary.operator {
            UnaryOperator::Void => true,
            UnaryOperator::Typeof if in_boolean_position => true,
            operator => constant(&unary.argument, operator == UnaryOperator::LogicalNot),
        },
        Expression::BinaryExpression(binary) => {
            binary.operator != BinaryOperator::In
                && constant(&binary.left, false)
                && constant(&binary.right, false)
        }
        Expression::LogicalExpression(logical) => {
            let left = constant(&logical.left, in_boolean_position);
            let right = constant(&logical.right, in_boolean_position);
            // One side that decides the result is enough, on the right only for the truthiness
            let left_decides = left && is_logical_identity(&logical.left, logical.operator);
            let right_decides = right
                && in_boolean_position
                && is_logical_identity(&logical.right, logical.operator);
            (left && right) || left_decides || right_decides
        }
        Expression::NewExpression(_) => in_boolean_position,
        Expression::AssignmentExpression(assignment) => match assignment.operator {
            AssignmentOperator::Assign => constant(&assignment.right, in_boolean_position),
            AssignmentOperator::LogicalOr if in_boolean_position => {
                is_logical_identity(&assignment.right, LogicalOperator::Or)
            }
            AssignmentOperator::LogicalAnd if in_boolean_position => {
                is_logical_identity(&assignment.right, LogicalOperator::And)
            }
            _ => false,
        },
        Expression::SequenceExpression(sequence) => {
            sequence.expressions.last().is_some_and(|last| constant(last, in_boolean_position))
        }
        Expression::CallExpression(call) => is_constant_boolean_call(call, ctx),
        Expression::Identifier(identifier) => {
            identifier.name == "undefined" && is_global_reference(identifier, ctx)
        }
        _ => false,
    }
}

/// `Boolean()` or `Boolean(constant)`, where `Boolean` is the built-in.
pub fn is_constant_boolean_call(call: &CallExpression, ctx: &LintContext) -> bool {
    let Expression::Identifier(callee) = call.callee.without_parentheses() else { return false };
    callee.name == "Boolean"
        && call.arguments.first().is_none_or(|argument| {
            let argument = match argument {
                Argument::SpreadElement(spread) => &spread.argument,
                argument => argument.to_expression(),
            };
            is_constant(argument, true, ctx)
        })
        && is_global_reference(callee, ctx)
}

/// Whether the value alone decides what `operator` gives, such as `true` for `||`.
fn is_logical_identity(expression: &Expression, operator: LogicalOperator) -> bool {
    match expression.without_parentheses() {
        Expression::BooleanLiteral(literal) => is_identity(literal.value, operator),
        Expression::NullLiteral(_) => is_identity(false, operator),
        Expression::NumericLiteral(literal) => {
            is_identity(literal.value != 0.0 && !literal.value.is_nan(), operator)
        }
        Expression::BigIntLiteral(literal) => is_identity(literal.value.as_str() != "0", operator),
        Expression::StringLiteral(literal) => is_identity(!literal.value.is_empty(), operator),
        Expression::RegExpLiteral(_) => is_identity(true, operator),
        Expression::UnaryExpression(unary) => {
            operator == LogicalOperator::And && unary.operator == UnaryOperator::Void
        }
        // `false` decides `&&` but not `||`
        Expression::LogicalExpression(logical) => {
            operator == logical.operator
                && (is_logical_identity(&logical.left, operator)
                    || is_logical_identity(&logical.right, operator))
        }
        Expression::AssignmentExpression(assignment) => {
            let is_same = match assignment.operator {
                AssignmentOperator::LogicalOr => operator == LogicalOperator::Or,
                AssignmentOperator::LogicalAnd => operator == LogicalOperator::And,
                _ => false,
            };
            is_same && is_logical_identity(&assignment.right, operator)
        }
        _ => false,
    }
}

fn is_identity(truthiness: bool, operator: LogicalOperator) -> bool {
    match operator {
        LogicalOperator::Or => truthiness,
        LogicalOperator::And => !truthiness,
        LogicalOperator::Coalesce => false,
    }
}
