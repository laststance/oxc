use oxc_ast::{
    AstKind,
    ast::{
        AssignmentExpression, AssignmentTarget, Expression, ForStatement, SimpleAssignmentTarget,
    },
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{AssignmentOperator, BinaryOperator, UpdateOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_react_dom_static_value::{Value, static_value},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct ForDirection;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a `for` loop whose counter moves away from the limit in its condition.
    ///
    /// ### Why is this bad?
    ///
    /// Such a loop never ends.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (var i = 0; i < 10; i--) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (var i = 0; i < 10; i++) {}
    /// ```
    ForDirection,
    eslint,
    correctness,
    tokens,
    version = "1.100.0",
    short_description =
        "Enforce `for` loop update clause moving the counter in the right direction.",
);

/// An update of the counter: `counter++` or `counter += value`.
enum Change<'e, 'a> {
    Update(UpdateOperator),
    Assignment(&'e AssignmentExpression<'a>),
}

/// Collects the parts of the update clause that write to the counter.
fn changes_of<'e, 'a>(
    expression: &'e Expression<'a>,
    counter: &str,
    changes: &mut Vec<Change<'e, 'a>>,
) {
    match expression.without_parentheses() {
        Expression::SequenceExpression(sequence) => {
            for expression in &sequence.expressions {
                changes_of(expression, counter, changes);
            }
        }
        Expression::UpdateExpression(update)
            if matches!(
                &update.argument,
                SimpleAssignmentTarget::AssignmentTargetIdentifier(id) if id.name == counter
            ) =>
        {
            changes.push(Change::Update(update.operator));
        }
        Expression::AssignmentExpression(assignment)
            if matches!(
                &assignment.left,
                AssignmentTarget::AssignmentTargetIdentifier(id) if id.name == counter
            ) =>
        {
            changes.push(Change::Assignment(assignment));
        }
        _ => {}
    }
}

/// `1` if the value counts up, `-1` if it counts down, `0` if nobody can tell.
fn sign_of<'a>(value: &'a Expression<'a>, ctx: &LintContext<'a>) -> i8 {
    let number = match static_value(value, ctx) {
        Some(Value::Number(number)) => number,
        Some(Value::Boolean(value)) => f64::from(u8::from(value)),
        Some(Value::BigInt(digits)) => match digits.as_str() {
            "0" => 0.0,
            digits if digits.starts_with('-') => -1.0,
            _ => 1.0,
        },
        _ => return 0,
    };
    // `NaN` is neither
    if number > 0.0 {
        1
    } else if number < 0.0 {
        -1
    } else {
        0
    }
}

/// Which way a change moves the counter.
fn direction_of<'a>(change: &Change<'a, 'a>, ctx: &LintContext<'a>) -> i8 {
    match change {
        Change::Update(UpdateOperator::Increment) => 1,
        Change::Update(UpdateOperator::Decrement) => -1,
        Change::Assignment(assignment) => match assignment.operator {
            AssignmentOperator::Addition => sign_of(&assignment.right, ctx),
            AssignmentOperator::Subtraction => -sign_of(&assignment.right, ctx),
            _ => 0,
        },
    }
}

/// Reports a loop whose update moves a counter of its test the wrong way.
fn check<'a>(statement: &'a ForStatement<'a>, ctx: &LintContext<'a>) {
    let (Some(Expression::BinaryExpression(test)), Some(update)) =
        (statement.test.as_ref().map(Expression::without_parentheses), &statement.update)
    else {
        return;
    };
    let counts_up = match test.operator {
        BinaryOperator::LessThan | BinaryOperator::LessEqualThan => true,
        BinaryOperator::GreaterThan | BinaryOperator::GreaterEqualThan => false,
        _ => return,
    };
    for (side, is_left) in [(&test.left, true), (&test.right, false)] {
        let Expression::Identifier(counter) = side.without_parentheses() else { continue };
        // The counter on the right of `<` has to count down
        let wrong = if counts_up == is_left { -1 } else { 1 };
        let mut changes = vec![];
        changes_of(update, &counter.name, &mut changes);
        let [change] = changes.as_slice() else { continue };
        if direction_of(change, ctx) != wrong {
            continue;
        }
        let source_code = ctx.source_code();
        let Some(token) = source_code.token_before(statement.body.span().start) else { return };
        ctx.diagnostic(
            OxcDiagnostic::warn(
                "The update clause in this loop moves the variable in the wrong direction.",
            )
            .with_label(Span::new(statement.span.start, token.end())),
        );
    }
}

impl Rule for ForDirection {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if let AstKind::ForStatement(statement) = node.kind() {
            check(statement, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ForDirection>();
}
