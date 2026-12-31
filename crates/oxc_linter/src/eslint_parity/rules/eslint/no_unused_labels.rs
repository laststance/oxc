use oxc_ast::{
    AstKind,
    ast::{Expression, LabeledStatement, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::is_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnusedLabels;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows labels that no `break` or `continue` uses.
    ///
    /// ### Why is this bad?
    ///
    /// The label does nothing, so it is likely left over from an earlier version of the code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// OUTER: for (const row of rows) {
    ///   if (row.isLast) break;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// OUTER: for (const row of rows) {
    ///   for (const cell of row.cells) {
    ///     if (cell.isLast) break OUTER;
    ///   }
    /// }
    /// ```
    NoUnusedLabels,
    eslint,
    correctness,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow unused labels.",
);

/// Whether a `break` or `continue` inside of the statement jumps to its label.
fn is_used<'a>(
    node: &AstNode<'a>,
    statement: &LabeledStatement<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let nodes = ctx.nodes();
    let name = statement.label.name.as_str();
    nodes
        .iter()
        // Inner nodes follow right after their parent
        .skip(node.id().index())
        .take_while(|inner| statement.span.contains_inclusive(inner.span()))
        .any(|inner| {
            let label = match inner.kind() {
                AstKind::BreakStatement(jump) => &jump.label,
                AstKind::ContinueStatement(jump) => &jump.label,
                _ => return false,
            };
            label.as_ref().is_some_and(|label| label.name == name)
                // An inner function can use the same name for a label of its own
                && nodes.ancestors(inner.id()).find(|around| {
                    matches!(
                        around.kind(),
                        AstKind::LabeledStatement(it) if it.label.name == name
                    )
                })
                .is_some_and(|target| target.id() == node.id())
        })
}

/// Whether the label can go without a change in what the code does.
fn is_fixable<'a>(
    node: &AstNode<'a>,
    statement: &LabeledStatement<'a>,
    ctx: &LintContext<'a>,
) -> bool {
    let source_code = ctx.source_code();
    let body = statement.body.span();
    if source_code.comments_exist_between(statement.label.span.end, body.start) {
        return false;
    }
    let mut ancestors = ctx
        .nodes()
        .ancestor_kinds(node.id())
        .skip_while(|kind| matches!(kind, AstKind::LabeledStatement(_)));
    let starts_a_body = match ancestors.next() {
        Some(AstKind::Program(_)) => true,
        Some(AstKind::FunctionBody(_)) => ancestors.next().is_some_and(is_function),
        _ => false,
    };
    // A string there would turn into a directive
    if starts_a_body
        && let Statement::ExpressionStatement(expression) = &statement.body
        && match expression.expression.without_parentheses() {
            Expression::StringLiteral(_) => true,
            Expression::TemplateLiteral(template) => template.expressions.is_empty(),
            _ => false,
        }
    {
        return false;
    }
    // `foo()\nLABEL: [1].forEach(...)` would go on with the line before
    let is_safe_before = source_code
        .token_before(statement.span.start)
        .is_none_or(|token| matches!(source_code.value(token), ":" | ";" | "{"));
    is_safe_before || !ctx.source_range(body).starts_with(['(', '[', '-', '+', '/', '`'])
}

impl Rule for NoUnusedLabels {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::LabeledStatement(statement) = node.kind() else { return };
        if is_used(node, statement, ctx) {
            return;
        }
        let label = &statement.label;
        let diagnostic =
            OxcDiagnostic::warn(format!("'{}:' is defined but never used.", label.name))
                .with_label(label.span);
        if is_fixable(node, statement, ctx) {
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                fixer.delete_range(Span::new(statement.span.start, statement.body.span().start))
            });
        } else {
            ctx.diagnostic(diagnostic);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnusedLabels>();
}
