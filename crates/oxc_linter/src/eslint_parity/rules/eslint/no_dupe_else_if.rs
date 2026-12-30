use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::LogicalOperator;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::ast_utils::equal_tokens},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoDupeElseIf;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an `else if` test that an earlier test of the chain already covers.
    ///
    /// ### Why is this bad?
    ///
    /// The branch can never run.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (a) {} else if (b) {} else if (a) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (a) {} else if (b) {} else if (c) {}
    /// ```
    NoDupeElseIf,
    eslint,
    correctness,
    tokens,
    version = "1.100.0",
    short_description = "Disallow duplicate conditions in if-else-if chains.",
);

/// The operands that `operator` joins.
fn split<'b, 'a>(
    operator: LogicalOperator,
    expression: &'b Expression<'a>,
    operands: &mut Vec<&'b Expression<'a>>,
) {
    match expression.without_parentheses() {
        Expression::LogicalExpression(logical) if logical.operator == operator => {
            split(operator, &logical.left, operands);
            split(operator, &logical.right, operands);
        }
        expression => operands.push(expression),
    }
}

/// The `||` operands of a test, each split into its `&&` operands.
fn or_of_ands<'b, 'a>(expression: &'b Expression<'a>) -> Vec<Vec<&'b Expression<'a>>> {
    let mut or_operands = vec![];
    split(LogicalOperator::Or, expression, &mut or_operands);
    or_operands
        .into_iter()
        .map(|operand| {
            let mut and_operands = vec![];
            split(LogicalOperator::And, operand, &mut and_operands);
            and_operands
        })
        .collect()
}

/// Whether two conditions are the same, also with `||` or `&&` turned around.
fn equal(a: &Expression, b: &Expression, source_code: &SourceCode, is_typescript: bool) -> bool {
    let (a, b) = (a.without_parentheses(), b.without_parentheses());
    if let (Expression::LogicalExpression(left), Expression::LogicalExpression(right)) = (a, b)
        && left.operator == right.operator
        && left.operator != LogicalOperator::Coalesce
    {
        let equal = |a, b| equal(a, b, source_code, is_typescript);
        return (equal(&left.left, &right.left) && equal(&left.right, &right.right))
            || (equal(&left.left, &right.right) && equal(&left.right, &right.left));
    }
    equal_tokens(source_code, a.span(), b.span(), is_typescript)
}

impl Rule for NoDupeElseIf {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::IfStatement(statement) = node.kind() else { return };
        let is_alternate = |parent: AstKind<'a>, child: AstKind<'a>| {
            matches!(
                parent,
                AstKind::IfStatement(parent)
                    if parent.alternate.as_ref().is_some_and(|other| other.span() == child.span())
            )
        };
        let mut ancestors = ctx.nodes().ancestor_kinds(node.id());
        let Some(mut around) = ancestors.next() else { return };
        // Only an `else if` has tests before it
        if !is_alternate(around, node.kind()) {
            return;
        }

        let source_code = ctx.source_code();
        let is_typescript = ctx.source_type().is_typescript();
        let test = statement.test.without_parentheses();
        let mut conditions = vec![test];
        if matches!(test, Expression::LogicalExpression(and) if and.operator == LogicalOperator::And)
        {
            split(LogicalOperator::And, test, &mut conditions);
        }
        let mut to_check: Vec<_> = conditions.into_iter().map(or_of_ands).collect();

        let mut current = node.kind();
        while is_alternate(around, current) {
            current = around;
            let AstKind::IfStatement(earlier) = current else { return };
            let earlier = or_of_ands(&earlier.test);
            for or_operands in &mut to_check {
                or_operands.retain(|or_operand| {
                    !earlier.iter().any(|covering| {
                        covering.iter().all(|a| {
                            or_operand.iter().any(|b| equal(a, b, &source_code, is_typescript))
                        })
                    })
                });
            }
            if to_check.iter().any(Vec::is_empty) {
                ctx.diagnostic(
                    OxcDiagnostic::warn(
                        "This branch can never execute. Its condition is a duplicate or covered \
                         by previous conditions in the if-else-if chain.",
                    )
                    .with_label(test.span()),
                );
                return;
            }
            let Some(next) = ancestors.next() else { return };
            around = next;
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoDupeElseIf>();
}
