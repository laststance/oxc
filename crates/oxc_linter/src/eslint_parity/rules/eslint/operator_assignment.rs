use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::*};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{binary_precedence, precedence_of},
        eslint_tokens::{can_tokens_be_adjacent, is_parenthesised},
        same_reference::{Keys, Side, is_same_reference},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct OperatorAssignment(Mode);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require `a += b` where it says the same as `a = a + b`.
    #[default]
    Always,
    /// Disallow `a += b`.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows operators such as `+=`.
    ///
    /// ### Why is this bad?
    ///
    /// The short form names the variable once, so the two sides cannot drift apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"always"` option:
    /// ```js
    /// x = x + y;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// x += y;
    /// ```
    OperatorAssignment,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow assignment operator shorthand where possible.",
);

fn is_commutative(operator: BinaryOperator) -> bool {
    matches!(
        operator,
        BinaryOperator::Multiplication
            | BinaryOperator::BitwiseAnd
            | BinaryOperator::BitwiseXOR
            | BinaryOperator::BitwiseOR
    )
}

fn is_not_commutative(operator: BinaryOperator) -> bool {
    matches!(
        operator,
        BinaryOperator::Addition
            | BinaryOperator::Subtraction
            | BinaryOperator::Division
            | BinaryOperator::Remainder
            | BinaryOperator::ShiftLeft
            | BinaryOperator::ShiftRight
            | BinaryOperator::ShiftRightZeroFill
            | BinaryOperator::Exponential
    )
}

/// Whether naming the member once runs the same getters as naming it twice.
fn can_be_fixed(side: Side) -> bool {
    match side {
        Side::Name(_) => true,
        Side::Member(member) => {
            let object = member.object().without_parentheses();
            matches!(object, Expression::Identifier(_) | Expression::ThisExpression(_))
                && match member {
                    MemberExpression::ComputedMemberExpression(member) => {
                        member.expression.without_parentheses().is_literal()
                    }
                    _ => true,
                }
        }
        Side::Expression(_) | Side::Other => false,
    }
}

/// The token that the operator is, as far as `canTokensBeAdjacent` tells punctuators apart.
fn punctuator(operator: BinaryOperator) -> Kind {
    match operator {
        BinaryOperator::Addition => Kind::Plus,
        BinaryOperator::Subtraction => Kind::Minus,
        BinaryOperator::Division => Kind::Slash,
        _ => Kind::Star,
    }
}

/// The first token with this text between two offsets.
fn operator_token<'c>(
    start: u32,
    end: u32,
    operator: &str,
    ctx: &'c LintContext,
) -> Option<&'c Token> {
    let source_code = ctx.source_code();
    source_code
        .tokens_in(Span::new(start, end))
        .iter()
        .find(|token| source_code.value(token) == operator)
}

/// Reports `a = a + b`.
fn verify<'a>(assignment: &AssignmentExpression<'a>, ctx: &LintContext<'a>) {
    if assignment.operator != AssignmentOperator::Assign {
        return;
    }
    let Expression::BinaryExpression(binary) = assignment.right.without_parentheses() else {
        return;
    };
    let operator = binary.operator;
    if !is_commutative(operator) && !is_not_commutative(operator) {
        return;
    }
    let left = Side::of_target(&assignment.left);
    let first = Side::of(&binary.left);
    let is_first = is_same_reference(left, first, Keys::AsWritten);
    // Swapped operands only count for an operator that gives the same result then
    let is_match = is_first
        || (is_commutative(operator)
            && is_same_reference(left, Side::of(&binary.right), Keys::AsWritten));
    if !is_match {
        return;
    }

    let operator = operator.as_str();
    let diagnostic = OxcDiagnostic::warn(format!(
        "Assignment (=) can be replaced with operator assignment ({operator}=)."
    ))
    .with_label(assignment.span);
    // Swapping the operands would swap the order of their `valueOf` calls. An optional chain is no
    // member expression to the original here.
    let is_chain = matches!(binary.left.without_parentheses(), Expression::ChainExpression(_));
    if !is_first || is_chain || !can_be_fixed(left) || !can_be_fixed(first) {
        ctx.diagnostic(diagnostic);
        return;
    }
    let equals =
        operator_token(assignment.left.span().end, assignment.right.span().start, "=", ctx);
    let token = operator_token(binary.left.span().end, binary.right.span().start, operator, ctx);
    let (Some(equals), Some(token)) = (equals, token) else {
        ctx.diagnostic(diagnostic);
        return;
    };
    if ctx.source_code().comments_exist_between(equals.end(), token.start()) {
        ctx.diagnostic(diagnostic);
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let left_text = ctx.source_range(Span::new(assignment.span.start, equals.start()));
        let right_text = ctx.source_range(Span::new(token.end(), binary.span.end));
        fixer.replace(assignment.span, format!("{left_text}{operator}={right_text}"))
    });
}

/// Reports `a += b`.
fn prohibit<'a>(assignment: &AssignmentExpression<'a>, ctx: &LintContext<'a>) {
    let Some(binary_operator) = assignment.operator.to_binary_operator() else { return };
    let operator = assignment.operator.as_str();
    let diagnostic =
        OxcDiagnostic::warn(format!("Unexpected operator assignment ({operator}) shorthand."))
            .with_label(assignment.span);
    if !can_be_fixed(Side::of_target(&assignment.left)) {
        ctx.diagnostic(diagnostic);
        return;
    }
    let source_code = ctx.source_code();
    let right = &assignment.right;
    let first = source_code.first_token(assignment.span);
    let token = operator_token(assignment.left.span().end, right.span().start, operator, ctx);
    let (Some(first), Some(token)) = (first, token) else {
        ctx.diagnostic(diagnostic);
        return;
    };
    // The fix writes the left side twice
    if source_code.comments_exist_between(first.end(), token.start()) {
        ctx.diagnostic(diagnostic);
        return;
    }
    ctx.diagnostic_with_fix(diagnostic, |fixer| {
        let left_text = ctx.source_range(Span::new(assignment.span.start, token.start()));
        let new_operator = binary_operator.as_str();
        let inner = right.without_parentheses();
        let kind = ctx.nodes().get_node(inner.node_id()).kind();
        let right_text = if precedence_of(kind) <= binary_precedence(binary_operator)
            && !is_parenthesised(&source_code, inner.span())
        {
            let before = ctx.source_range(Span::new(token.end(), inner.span().start));
            format!("{before}({})", ctx.source_range(inner.span()))
        } else {
            let next = source_code.token_or_comment_after(token.end());
            let needs_space = next.is_some_and(|next| {
                next.start == token.end() && {
                    let next_token =
                        source_code.token_after(token.end()).filter(|t| t.start() == next.start);
                    !can_tokens_be_adjacent(
                        punctuator(binary_operator),
                        next_token.map(Token::kind),
                        source_code.text_of(next),
                    )
                }
            });
            let space = if needs_space { " " } else { "" };
            format!("{space}{}", ctx.source_range(Span::new(token.end(), assignment.span.end)))
        };
        fixer
            .replace(assignment.span, format!("{left_text}= {left_text}{new_operator}{right_text}"))
    });
}

impl Rule for OperatorAssignment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        match self.0 {
            Mode::Always => verify(assignment, ctx),
            Mode::Never => prohibit(assignment, ctx),
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<OperatorAssignment>();
}
