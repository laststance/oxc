use oxc_ast::{
    AstKind,
    ast::{AssignmentTarget, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    fixer::{RuleFix, RuleFixer},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoConfusingNonNullAssertion;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a `!` right before `=`, `==`, `===`, `in` or `instanceof`.
    ///
    /// ### Why is this bad?
    ///
    /// `a! == b` looks very much like `a !== b`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// if (a! == b) {
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// if (a == b) {
    /// }
    /// ```
    NoConfusingNonNullAssertion,
    typescript,
    suspicious,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow non-null assertion in locations that may be confusing.",
);

impl Rule for NoConfusingNonNullAssertion {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, left, is_assertion, operator) = match node.kind() {
            AstKind::BinaryExpression(binary)
                if matches!(
                    binary.operator,
                    BinaryOperator::Equality
                        | BinaryOperator::StrictEquality
                        | BinaryOperator::In
                        | BinaryOperator::Instanceof
                ) =>
            {
                let left = binary.left.without_parentheses();
                (
                    binary.span,
                    left.span(),
                    matches!(left, Expression::TSNonNullExpression(_)),
                    binary.operator.as_str(),
                )
            }
            AstKind::AssignmentExpression(assignment)
                if assignment.operator == AssignmentOperator::Assign =>
            {
                let left = assignment.left.span();
                let is_assertion =
                    matches!(assignment.left, AssignmentTarget::TSNonNullExpression(_));
                (assignment.span, left, is_assertion, "=")
            }
            _ => return,
        };
        let source_code = ctx.source_code();
        let Some(bang) = source_code.last_token(left) else { return };
        if source_code.value(bang) != "!"
            || source_code.token_after(left.end).is_some_and(|next| source_code.value(next) == ")")
        {
            return;
        }
        let message = match operator {
            "=" => "Confusing combination of non-null assertion and assignment like `a! = b`, \
                    which looks very similar to `a != b`."
                .to_string(),
            "==" | "===" => "Confusing combination of non-null assertion and equality test like \
                             `a! == b`, which looks very similar to `a !== b`."
                .to_string(),
            _ => format!(
                "Confusing combination of non-null assertion and `{operator}` operator like `a! \
                 {operator} b`, which might be misinterpreted as `!(a {operator} b)`."
            ),
        };
        let fixer = RuleFixer::new(crate::fixer::FixKind::Suggestion, ctx);
        let remove =
            |message: String| -> RuleFix { fixer.delete_range(bang.span()).with_message(message) };
        let wrap = || -> RuleFix {
            let mut fix = fixer.new_fix_with_capacity(2);
            fix.push(fixer.insert_text_before(&left, "("));
            fix.push(fixer.insert_text_after(&left, ")"));
            fix.with_message(format!(
                "Wrap the left-hand side in parentheses to avoid confusion with \"{operator}\" \
                 operator."
            ))
        };
        let mut suggestions = Vec::with_capacity(2);
        if is_assertion {
            match operator {
                "=" => suggestions.push(remove(
                    "Remove unnecessary non-null assertion (!) in assignment left-hand side."
                        .to_string(),
                )),
                "==" | "===" => suggestions.push(remove(
                    "Remove unnecessary non-null assertion (!) in equality test.".to_string(),
                )),
                _ => {
                    suggestions.push(remove(format!(
                        "Remove possibly unnecessary non-null assertion (!) in the left operand \
                         of the `{operator}` operator."
                    )));
                    suggestions.push(wrap());
                }
            }
        } else {
            suggestions.push(wrap());
        }
        ctx.diagnostic_with_suggestions(OxcDiagnostic::warn(message).with_label(span), suggestions);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConfusingNonNullAssertion>();
}
