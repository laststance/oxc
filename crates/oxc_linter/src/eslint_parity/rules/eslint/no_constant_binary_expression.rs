use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ArrayExpressionElement, BinaryExpression, Expression, LogicalExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::is_global_reference,
        constant_expressions::{is_constant, is_constant_boolean_call},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoConstantBinaryExpression(NoConstantBinaryExpressionConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoConstantBinaryExpressionConfig {
    /// Also report `<`, `<=`, `>` and `>=` between two literals.
    check_relational_comparisons: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows comparisons and `&&`, `||`, `??` whose result does not depend on the program.
    ///
    /// ### Why is this bad?
    ///
    /// It is most often a mistake about precedence or about what is compared.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const a = !x == null;
    /// const b = x === {};
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const a = x == null;
    /// const b = Object.keys(x).length === 0;
    /// ```
    NoConstantBinaryExpression,
    eslint,
    correctness,
    config = NoConstantBinaryExpressionConfig,
    version = "1.100.0",
    short_description = "Disallow expressions where the operation does not affect the value.",
);

/// The globals of the latest ECMAScript in `eslint/conf/globals.js`.
const ECMASCRIPT_GLOBALS: &[&str] = &[
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "AsyncDisposableStack",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "DisposableStack",
    "Error",
    "EvalError",
    "FinalizationRegistry",
    "Float16Array",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "Iterator",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Set",
    "SharedArrayBuffer",
    "String",
    "SuppressedError",
    "Symbol",
    "SyntaxError",
    "Temporal",
    "TypeError",
    "URIError",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "WeakMap",
    "WeakRef",
    "WeakSet",
    "constructor",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "escape",
    "eval",
    "globalThis",
    "hasOwnProperty",
    "isFinite",
    "isNaN",
    "isPrototypeOf",
    "parseFloat",
    "parseInt",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "undefined",
    "unescape",
    "valueOf",
];

const ALWAYS_NEW: &str =
    "Unexpected comparison to newly constructed object. These two values can never be equal.";

/// The name of a callee that is a built-in.
fn builtin_callee<'a>(callee: &Expression<'a>, ctx: &LintContext<'a>) -> Option<&'a str> {
    let Expression::Identifier(callee) = callee.without_parentheses() else { return None };
    is_global_reference(callee, ctx).then_some(callee.name.as_str())
}

fn is_undefined(expression: &Expression, ctx: &LintContext) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::Identifier(id) if id.name == "undefined" && is_global_reference(id, ctx)
    )
}

fn is_null_or_undefined(expression: &Expression, ctx: &LintContext) -> bool {
    match expression.without_parentheses() {
        Expression::NullLiteral(_) => true,
        Expression::UnaryExpression(unary) => unary.operator == UnaryOperator::Void,
        _ => is_undefined(expression, ctx),
    }
}

fn is_literal(expression: &Expression) -> bool {
    matches!(
        expression,
        Expression::BooleanLiteral(_)
            | Expression::NullLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::BigIntLiteral(_)
            | Expression::RegExpLiteral(_)
            | Expression::StringLiteral(_)
    )
}

/// Whether it is certain that the value is nullish, or certain that it is not.
///
/// @param non_nullish - Do not count a value that is certainly nullish.
fn has_constant_nullishness<'a>(
    expression: &Expression<'a>,
    non_nullish: bool,
    ctx: &LintContext<'a>,
) -> bool {
    let expression = expression.without_parentheses();
    if non_nullish && is_null_or_undefined(expression, ctx) {
        return false;
    }
    match expression {
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::NewExpression(_)
        | Expression::TemplateLiteral(_)
        | Expression::UpdateExpression(_)
        | Expression::BinaryExpression(_)
        | Expression::PrivateInExpression(_)
        | Expression::UnaryExpression(_) => true,
        Expression::CallExpression(call) => matches!(
            builtin_callee(&call.callee, ctx),
            Some("Boolean" | "String" | "Number" | "Symbol" | "BigInt")
        ),
        Expression::LogicalExpression(logical) => {
            logical.operator == LogicalOperator::Coalesce
                && has_constant_nullishness(&logical.right, true, ctx)
        }
        Expression::AssignmentExpression(assignment) => {
            if assignment.operator == AssignmentOperator::Assign {
                has_constant_nullishness(&assignment.right, non_nullish, ctx)
            } else {
                // The others give a number or a string
                !assignment.operator.is_logical()
            }
        }
        Expression::SequenceExpression(sequence) => sequence
            .expressions
            .last()
            .is_some_and(|last| has_constant_nullishness(last, non_nullish, ctx)),
        expression => is_literal(expression) || is_undefined(expression, ctx),
    }
}

/// Whether the expression is certainly `true` or `false`, one of the two.
fn is_static_boolean(expression: &Expression, ctx: &LintContext) -> bool {
    match expression.without_parentheses() {
        Expression::BooleanLiteral(_) => true,
        Expression::CallExpression(call) => is_constant_boolean_call(call, ctx),
        Expression::UnaryExpression(unary) => {
            unary.operator == UnaryOperator::LogicalNot && is_constant(&unary.argument, true, ctx)
        }
        _ => false,
    }
}

/// Whether `value == true` always gives the same answer.
fn has_constant_loose_boolean_comparison(expression: &Expression, ctx: &LintContext) -> bool {
    match expression.without_parentheses() {
        Expression::ObjectExpression(_)
        | Expression::ClassExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_) => true,
        Expression::ArrayExpression(array) => {
            let values = array.elements.iter().filter(|element| {
                !matches!(
                    element,
                    ArrayExpressionElement::Elision(_) | ArrayExpressionElement::SpreadElement(_)
                )
            });
            array.elements.is_empty() || values.count() > 1
        }
        Expression::UnaryExpression(unary) => match unary.operator {
            UnaryOperator::Void | UnaryOperator::Typeof => true,
            UnaryOperator::LogicalNot => is_constant(&unary.argument, true, ctx),
            _ => false,
        },
        Expression::CallExpression(call) => is_constant_boolean_call(call, ctx),
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        Expression::AssignmentExpression(assignment) => {
            assignment.operator == AssignmentOperator::Assign
                && has_constant_loose_boolean_comparison(&assignment.right, ctx)
        }
        Expression::SequenceExpression(sequence) => sequence
            .expressions
            .last()
            .is_some_and(|last| has_constant_loose_boolean_comparison(last, ctx)),
        expression => is_literal(expression) || is_undefined(expression, ctx),
    }
}

/// Whether `value === true` always gives the same answer.
fn has_constant_strict_boolean_comparison<'a>(
    expression: &Expression<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    match expression.without_parentheses() {
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::NewExpression(_)
        | Expression::TemplateLiteral(_)
        | Expression::UpdateExpression(_) => true,
        Expression::BinaryExpression(binary) => matches!(
            binary.operator.as_str(),
            "+" | "-" | "*" | "/" | "%" | "|" | "^" | "&" | "**" | "<<" | ">>" | ">>>"
        ),
        Expression::UnaryExpression(unary) => match unary.operator {
            UnaryOperator::Delete => false,
            UnaryOperator::LogicalNot => is_constant(&unary.argument, true, ctx),
            _ => true,
        },
        Expression::SequenceExpression(sequence) => sequence
            .expressions
            .last()
            .is_some_and(|last| has_constant_strict_boolean_comparison(last, ctx)),
        Expression::AssignmentExpression(assignment) => {
            if assignment.operator == AssignmentOperator::Assign {
                has_constant_strict_boolean_comparison(&assignment.right, ctx)
            } else {
                !assignment.operator.is_logical()
            }
        }
        Expression::CallExpression(call) => match builtin_callee(&call.callee, ctx) {
            Some("String" | "Number" | "BigInt" | "Symbol") => true,
            Some("Boolean") => is_constant_boolean_call(call, ctx),
            _ => false,
        },
        expression => is_literal(expression) || is_undefined(expression, ctx),
    }
}

/// Whether every evaluation makes a new object.
fn is_always_new<'a>(expression: &Expression<'a>, ctx: &LintContext<'a>) -> bool {
    match expression.without_parentheses() {
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::RegExpLiteral(_) => true,
        // A constructor of the user could give the same object again
        Expression::NewExpression(call) => {
            builtin_callee(&call.callee, ctx).is_some_and(|name| ECMASCRIPT_GLOBALS.contains(&name))
        }
        Expression::SequenceExpression(sequence) => {
            sequence.expressions.last().is_some_and(|last| is_always_new(last, ctx))
        }
        Expression::AssignmentExpression(assignment) => {
            assignment.operator == AssignmentOperator::Assign
                && is_always_new(&assignment.right, ctx)
        }
        Expression::ConditionalExpression(conditional) => {
            is_always_new(&conditional.consequent, ctx)
                && is_always_new(&conditional.alternate, ctx)
        }
        _ => false,
    }
}

/// `b`, if `a` and the operator fix what comparing with it gives.
fn constant_operand<'b, 'a>(
    a: &Expression<'a>,
    b: &'b Expression<'a>,
    operator: BinaryOperator,
    ctx: &LintContext<'a>,
) -> Option<&'b Expression<'a>> {
    let is_strict = match operator {
        BinaryOperator::Equality | BinaryOperator::Inequality => false,
        BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => true,
        _ => return None,
    };
    let is_constant = (is_null_or_undefined(a, ctx) && has_constant_nullishness(b, false, ctx))
        || (is_static_boolean(a, ctx)
            && if is_strict {
                has_constant_strict_boolean_comparison(b, ctx)
            } else {
                has_constant_loose_boolean_comparison(b, ctx)
            });
    is_constant.then_some(b)
}

/// A literal, a signed literal, `undefined` or a template without parts.
fn is_static_literal(expression: &Expression, ctx: &LintContext) -> bool {
    match expression.without_parentheses() {
        Expression::UnaryExpression(unary) => {
            matches!(
                unary.operator,
                UnaryOperator::UnaryNegation | UnaryOperator::UnaryPlus | UnaryOperator::BitwiseNot
            ) && is_literal(unary.argument.without_parentheses())
        }
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        expression => is_literal(expression) || is_undefined(expression, ctx),
    }
}

fn report(message: String, span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

fn check_logical<'a>(logical: &LogicalExpression<'a>, ctx: &LintContext<'a>) {
    let left = &logical.left;
    let property = match logical.operator {
        LogicalOperator::Coalesce if has_constant_nullishness(left, false, ctx) => "nullishness",
        LogicalOperator::And | LogicalOperator::Or if is_constant(left, true, ctx) => "truthiness",
        _ => return,
    };
    report(
        format!(
            "Unexpected constant {property} on the left-hand side of a `{}` expression.",
            logical.operator.as_str()
        ),
        left.without_parentheses().span(),
        ctx,
    );
}

impl NoConstantBinaryExpression {
    fn check_binary<'a>(&self, binary: &BinaryExpression<'a>, ctx: &LintContext<'a>) {
        let BinaryExpression { left, right, operator, .. } = binary;
        let operator = *operator;
        let text = operator.as_str();
        let compared = |operand: &Expression, other_side: &str| {
            report(
                format!(
                    "Unexpected constant binary expression. Compares constantly with the \
                     {other_side}-hand side of the `{text}`."
                ),
                operand.without_parentheses().span(),
                ctx,
            );
        };
        if let Some(operand) = constant_operand(left, right, operator, ctx) {
            compared(operand, "left");
            return;
        }
        if let Some(operand) = constant_operand(right, left, operator, ctx) {
            compared(operand, "right");
            return;
        }

        let new = |operand: &Expression, message: &str| {
            report(message.to_string(), operand.without_parentheses().span(), ctx);
        };
        match operator {
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality => {
                if is_always_new(left, ctx) {
                    new(left, ALWAYS_NEW);
                } else if is_always_new(right, ctx) {
                    new(right, ALWAYS_NEW);
                }
            }
            // Two objects compare by identity, also with `==`
            BinaryOperator::Equality | BinaryOperator::Inequality => {
                if is_always_new(left, ctx) && is_always_new(right, ctx) {
                    new(
                        left,
                        "Unexpected comparison of two newly constructed objects. These two values \
                         can never be equal.",
                    );
                }
            }
            operator
                if operator.is_compare()
                    && self.0.check_relational_comparisons
                    && is_static_literal(left, ctx)
                    && is_static_literal(right, ctx) =>
            {
                report(
                    format!(
                        "Unexpected constant relational comparison. Both sides of the `{text}` are \
                         literal values."
                    ),
                    binary.span,
                    ctx,
                );
            }
            _ => {}
        }
    }
}

impl Rule for NoConstantBinaryExpression {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoConstantBinaryExpressionConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::LogicalExpression(logical) => check_logical(logical, ctx),
            AstKind::BinaryExpression(binary) => self.check_binary(binary, ctx),
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConstantBinaryExpression>();
}
