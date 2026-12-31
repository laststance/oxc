//! `gatherLogicalOperands.ts`, what each part of `a && b && c` checks.

use oxc_ast::{
    AstKind,
    ast::{
        BinaryExpression, BinaryOperator, Expression, LogicalExpression, LogicalOperator,
        UnaryOperator,
    },
};
use oxc_type_aware::checker::{LiteralValue, TypeFlags};

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{
            intersection_constituents, is_false_literal_type, is_type_flag_set, literal_text,
            union_constituents,
        },
        typescript::{is_reference_to_global_function, unparenthesized},
    },
};

use super::Config;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NullishComparison {
    /// `x != null`
    NotEqualNullOrUndefined,
    /// `x == null`
    EqualNullOrUndefined,
    /// `x !== null`
    NotStrictEqualNull,
    /// `x === null`
    StrictEqualNull,
    /// `x !== undefined` or `typeof x !== 'undefined'`
    NotStrictEqualUndefined,
    /// `x === undefined` or `typeof x === 'undefined'`
    StrictEqualUndefined,
    /// `!x`
    NotBoolean,
    /// `x`
    Boolean,
}

/// A check that can be part of a chain.
#[derive(Clone, Copy)]
pub struct ValidOperand<'a> {
    pub compared: &'a Expression<'a>,
    pub comparison: NullishComparison,
    pub is_yoda: bool,
    pub node: &'a Expression<'a>,
}

/// A comparison with another value, such as `a.b === 1`. It can only end a chain.
#[derive(Clone, Copy)]
pub struct LastOperand<'a> {
    pub compared: &'a Expression<'a>,
    pub value: &'a Expression<'a>,
    /// `None` if both sides could be the end of the chain.
    pub is_yoda: Option<bool>,
    pub operator: BinaryOperator,
    pub node: &'a Expression<'a>,
}

pub enum Operand<'a> {
    Valid(ValidOperand<'a>),
    Last(LastOperand<'a>),
    Invalid,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ComparedValue {
    Null,
    Undefined,
    UndefinedText,
}

/// Collects the parts of a logical expression with one operator.
///
/// @returns The parts, and all logical expressions that they came from.
pub fn gather_logical_operands<'a>(
    left: &'a Expression<'a>,
    operator: LogicalOperator,
    right: &'a Expression<'a>,
    options: &Config,
    ctx: &LintContext<'a>,
) -> (Vec<&'a LogicalExpression<'a>>, Vec<Operand<'a>>) {
    let mut seen = vec![];
    let mut operands = vec![];
    let mut stack = vec![right, left];
    while let Some(current) = stack.pop() {
        match unparenthesized(current) {
            Expression::LogicalExpression(it) if it.operator == operator => {
                seen.push(&**it);
                stack.extend([&it.right, &it.left]);
            }
            operand => operands.push(operand),
        }
    }
    let count = operands.len();
    let gather = Gather { operator, options, ctx };
    let operands = operands
        .into_iter()
        .enumerate()
        .map(|(index, operand)| gather.operand(operand, index + 1 == count))
        .collect();
    (seen, operands)
}

struct Gather<'c, 'a> {
    operator: LogicalOperator,
    options: &'c Config,
    ctx: &'c LintContext<'a>,
}

impl<'a> Gather<'_, 'a> {
    fn operand(&self, node: &'a Expression<'a>, is_last: bool) -> Operand<'a> {
        let valid = |compared: &'a Expression<'a>, comparison: NullishComparison| {
            Operand::Valid(ValidOperand { compared, comparison, is_yoda: false, node })
        };
        match node {
            Expression::BinaryExpression(it) => self.comparison(node, it),
            Expression::UnaryExpression(it) => {
                let argument = unparenthesized(&it.argument);
                if it.operator == UnaryOperator::LogicalNot
                    && (is_last || self.can_be_nullish_check(argument, LogicalOperator::Or))
                {
                    valid(argument, NullishComparison::NotBoolean)
                } else {
                    Operand::Invalid
                }
            }
            Expression::LogicalExpression(_) | Expression::PrivateInExpression(_) => {
                Operand::Invalid
            }
            _ if is_last || self.can_be_nullish_check(node, LogicalOperator::And) => {
                valid(node, NullishComparison::Boolean)
            }
            _ => Operand::Invalid,
        }
    }

    fn comparison(&self, node: &'a Expression<'a>, it: &'a BinaryExpression<'a>) -> Operand<'a> {
        let (left, right) = (unparenthesized(&it.left), unparenthesized(&it.right));
        let (compared, value, is_yoda) = match compared_value(right) {
            Some(value) => (left, Some(value), false),
            None => (right, compared_value(left), true),
        };
        let is_negated =
            matches!(it.operator, BinaryOperator::Inequality | BinaryOperator::StrictInequality);
        let valid = |compared: &'a Expression<'a>, if_negated, otherwise| {
            let comparison = if is_negated { if_negated } else { otherwise };
            Operand::Valid(ValidOperand { compared, comparison, is_yoda, node })
        };
        if value == Some(ComparedValue::UndefinedText) {
            let argument = match compared {
                Expression::UnaryExpression(it) if it.operator == UnaryOperator::Typeof => {
                    unparenthesized(&it.argument)
                }
                _ => return Operand::Invalid,
            };
            // `typeof window` also works if nothing declares the name, `window?.x` does not
            if let Expression::Identifier(it) = argument
                && is_reference_to_global_function(
                    it.name.as_str(),
                    it.node_id.get(),
                    it.span,
                    self.ctx,
                )
            {
                return Operand::Invalid;
            }
            return valid(
                argument,
                NullishComparison::NotStrictEqualUndefined,
                NullishComparison::StrictEqualUndefined,
            );
        }
        if is_negated != (self.operator == LogicalOperator::Or) {
            match (it.operator, value) {
                (BinaryOperator::Inequality | BinaryOperator::Equality, Some(_)) => {
                    return valid(
                        compared,
                        NullishComparison::NotEqualNullOrUndefined,
                        NullishComparison::EqualNullOrUndefined,
                    );
                }
                (
                    BinaryOperator::StrictInequality | BinaryOperator::StrictEquality,
                    Some(ComparedValue::Null),
                ) => {
                    return valid(
                        compared,
                        NullishComparison::NotStrictEqualNull,
                        NullishComparison::StrictEqualNull,
                    );
                }
                (
                    BinaryOperator::StrictInequality | BinaryOperator::StrictEquality,
                    Some(ComparedValue::Undefined),
                ) => {
                    return valid(
                        compared,
                        NullishComparison::NotStrictEqualUndefined,
                        NullishComparison::StrictEqualUndefined,
                    );
                }
                _ => {}
            }
        }
        if !it.operator.is_equality() {
            return Operand::Invalid;
        }
        let (compared, value, is_yoda) = match (is_member_based(left), is_member_based(right)) {
            (true, false) => (left, right, Some(false)),
            (false, true) => (right, left, Some(true)),
            (true, true) => (left, right, None),
            (false, false) => return Operand::Invalid,
        };
        Operand::Last(LastOperand { compared, value, is_yoda, operator: it.operator, node })
    }

    /// `isValidFalseBooleanCheckType`, whether a check for a truthy value can only be about `null`
    /// and `undefined`.
    ///
    /// @param `narrowing` - Operator with which TypeScript removes a value such as `''` from the
    /// type. An optional chain would keep it.
    fn can_be_nullish_check(&self, node: &'a Expression<'a>, narrowing: LogicalOperator) -> bool {
        let types = self.ctx.types();
        let ty = types.type_of(node);
        let checker = types.checker();
        let parts = || union_constituents(&ty).iter().flat_map(intersection_constituents);
        if self.operator == narrowing
            && parts().any(|part| {
                is_false_literal_type(&checker, *part)
                    || literal_text(*part).is_some_and(|text| {
                        if is_type_flag_set(*part, TypeFlags::StringLiteral) {
                            text.is_empty()
                        } else {
                            text == "0"
                        }
                    })
                    || is_type_flag_set(*part, TypeFlags::BigIntLiteral)
                        && matches!(
                            part.as_literal_type().value(),
                            Some(LiteralValue::BigInt(value)) if value.base10_value.is_empty()
                        )
            })
        {
            return false;
        }
        let options = self.options;
        let mut allowed = TypeFlags::Null | TypeFlags::Undefined | TypeFlags::Object;
        for (is_on, flags) in [
            (options.check_any, TypeFlags::Any),
            (options.check_unknown, TypeFlags::Unknown),
            (options.check_string, TypeFlags::StringLike),
            (options.check_number, TypeFlags::NumberLike),
            (options.check_boolean, TypeFlags::BooleanLike),
            (options.check_big_int, TypeFlags::BigIntLike),
        ] {
            if is_on {
                allowed |= flags;
            }
        }
        parts().all(|part| is_type_flag_set(*part, allowed))
    }
}

fn compared_value(node: &Expression<'_>) -> Option<ComparedValue> {
    match node {
        Expression::NullLiteral(_) => Some(ComparedValue::Null),
        Expression::StringLiteral(it) if it.value == "undefined" => {
            Some(ComparedValue::UndefinedText)
        }
        Expression::Identifier(it) if it.name == "undefined" => Some(ComparedValue::Undefined),
        _ => None,
    }
}

/// `a.b` or `a.b()`.
fn is_member_based(node: &Expression<'_>) -> bool {
    match node {
        Expression::CallExpression(it) => unparenthesized(&it.callee).is_member_expression(),
        node => node.is_member_expression(),
    }
}

/// The node of an operand without its parentheses.
pub fn node_of<'a>(expression: &'a Expression<'a>) -> AstKind<'a> {
    AstKind::from_expression(unparenthesized(expression))
}
