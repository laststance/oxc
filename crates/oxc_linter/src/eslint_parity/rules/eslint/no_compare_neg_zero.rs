use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_b::is_undeclared_variable,
    fixer::RuleFixer, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoCompareNegZero;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows comparisons with `-0`.
    ///
    /// ### Why is this bad?
    ///
    /// `x === -0` is also true for `+0`. `Object.is(x, -0)` tells them apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (x === -0) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (Object.is(x, -0)) {}
    /// ```
    NoCompareNegZero,
    eslint,
    correctness,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow comparing against `-0`.",
);

fn is_negative_zero(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::UnaryExpression(unary)
            if unary.operator == UnaryOperator::UnaryNegation
                && matches!(
                    unary.argument.without_parentheses(),
                    Expression::NumericLiteral(number) if number.value == 0.0
                )
    )
}

impl Rule for NoCompareNegZero {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        // Only the comparisons
        if !(binary.operator.is_equality() || binary.operator.is_compare()) {
            return;
        }
        let left_is_zero = is_negative_zero(&binary.left);
        let right_is_zero = is_negative_zero(&binary.right);
        if !left_is_zero && !right_is_zero {
            return;
        }

        let operator = binary.operator.as_str();
        let left = binary.left.without_parentheses();
        let right = binary.right.without_parentheses();
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx).for_multifix();
        let mut remove_minus = fixer.new_fix_with_capacity(2);
        if left_is_zero {
            remove_minus.push(fixer.replace(left.span(), "0"));
        }
        if right_is_zero {
            remove_minus.push(fixer.replace(right.span(), "0"));
        }
        let mut suggestions = vec![
            remove_minus
                .with_message("Replace '-0' with '0' (keeps the current comparison behavior)."),
        ];

        // `Object.is` only stands for the strict operators
        let is_strict = matches!(
            binary.operator,
            BinaryOperator::StrictEquality | BinaryOperator::StrictInequality
        );
        if is_strict
            && !ctx.source_code().comments_exist_between(binary.span.start, binary.span.end)
            && is_builtin_object(node, ctx)
        {
            let operand = |expression: &Expression| {
                let text = ctx.source_range(expression.span());
                if matches!(expression, Expression::SequenceExpression(_)) {
                    format!("({text})")
                } else {
                    text.to_string()
                }
            };
            let (negation, message) = if binary.operator == BinaryOperator::StrictEquality {
                (
                    "",
                    "Replace with 'Object.is()' (changes the comparison to distinguish -0 from +0).",
                )
            } else {
                (
                    "!",
                    "Replace with '!Object.is()' (changes the comparison to distinguish -0 from +0).",
                )
            };
            let replacement = format!("{negation}Object.is({}, {})", operand(left), operand(right));
            suggestions.push(fixer.replace(binary.span, replacement).with_message(message));
        }

        ctx.diagnostic_with_suggestions(
            OxcDiagnostic::warn(format!(
                "Do not use the '{operator}' operator to compare against -0."
            ))
            .with_label(binary.span),
            suggestions,
        );
    }
}

/// Whether `Object` means the built-in where the comparison is.
fn is_builtin_object<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) -> bool {
    let scopes = ctx.scope_manager();
    is_undeclared_variable(ctx, scopes, scopes.scope_of(node.id(), ctx), "Object")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCompareNegZero>();
}
