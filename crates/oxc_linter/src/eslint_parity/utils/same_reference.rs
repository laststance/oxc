//! `astUtils.isSameReference`: whether two expressions surely read the same value.

use oxc_ast::ast::{AssignmentTarget, Expression, MemberExpression};

use crate::eslint_parity::utils::ast_utils::static_member_name;

/// Either side of a comparison, as far as `astUtils.isSameReference` tells them apart.
#[derive(Clone, Copy)]
pub enum Side<'e, 'a> {
    Name(&'e str),
    Member(&'e MemberExpression<'a>),
    Expression(&'e Expression<'a>),
    /// A TypeScript node or a pattern, which never counts as the same.
    Other,
}

impl<'e, 'a> Side<'e, 'a> {
    /// The side that an expression is.
    pub fn of(expression: &'e Expression<'a>) -> Self {
        let expression = expression.without_parentheses();
        match expression {
            Expression::Identifier(id) => Self::Name(id.name.as_str()),
            // An optional chain is the same reference as a plain one
            Expression::ChainExpression(chain) => {
                chain.expression.as_member_expression().map_or(Self::Other, Self::Member)
            }
            expression => {
                expression.as_member_expression().map_or(Self::Expression(expression), Self::Member)
            }
        }
    }

    /// The side that the left of an assignment is.
    pub fn of_target(target: &'e AssignmentTarget<'a>) -> Self {
        match target {
            AssignmentTarget::AssignmentTargetIdentifier(id) => Self::Name(id.name.as_str()),
            target => target.as_member_expression().map_or(Self::Other, Self::Member),
        }
    }
}

/// How two member expressions are compared.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Keys {
    /// `a.b` and `a["b"]` are the same.
    ByName,
    /// Both have to be written the same way, `disableStaticComputedKey` of the original.
    AsWritten,
}

/// Whether both sides surely read the same value.
pub fn is_same_reference(left: Side, right: Side, keys: Keys) -> bool {
    match (left, right) {
        (Side::Name(left), Side::Name(right)) => left == right,
        (Side::Member(left), Side::Member(right)) => is_same_member(left, right, keys),
        (Side::Expression(left), Side::Expression(right)) => is_same_value(left, right),
        _ => false,
    }
}

/// [`is_same_reference`] for two member expressions.
fn is_same_member(left: &MemberExpression, right: &MemberExpression, keys: Keys) -> bool {
    let is_same_object =
        || is_same_reference(Side::of(left.object()), Side::of(right.object()), keys);
    if keys == Keys::ByName
        && let Some(name) = static_member_name(left)
    {
        return is_same_object() && static_member_name(right) == Some(name);
    }
    match (left, right) {
        (
            MemberExpression::ComputedMemberExpression(left),
            MemberExpression::ComputedMemberExpression(right),
        ) => {
            is_same_object()
                && is_same_reference(Side::of(&left.expression), Side::of(&right.expression), keys)
        }
        (
            MemberExpression::StaticMemberExpression(left),
            MemberExpression::StaticMemberExpression(right),
        ) => is_same_object() && left.property.name == right.property.name,
        (
            MemberExpression::PrivateFieldExpression(left),
            MemberExpression::PrivateFieldExpression(right),
        ) => is_same_object() && left.field.name == right.field.name,
        _ => false,
    }
}

/// `this`, `super` and literals.
fn is_same_value(left: &Expression, right: &Expression) -> bool {
    match (left, right) {
        (Expression::ThisExpression(_), Expression::ThisExpression(_))
        | (Expression::Super(_), Expression::Super(_))
        | (Expression::NullLiteral(_), Expression::NullLiteral(_)) => true,
        (Expression::StringLiteral(left), Expression::StringLiteral(right)) => {
            left.value == right.value
        }
        #[expect(clippy::float_cmp, reason = "this is JavaScript `===`")]
        (Expression::NumericLiteral(left), Expression::NumericLiteral(right)) => {
            left.value == right.value
        }
        (Expression::BooleanLiteral(left), Expression::BooleanLiteral(right)) => {
            left.value == right.value
        }
        (Expression::BigIntLiteral(left), Expression::BigIntLiteral(right)) => {
            left.value == right.value
        }
        (Expression::RegExpLiteral(left), Expression::RegExpLiteral(right)) => {
            left.regex.to_string() == right.regex.to_string()
        }
        _ => false,
    }
}
