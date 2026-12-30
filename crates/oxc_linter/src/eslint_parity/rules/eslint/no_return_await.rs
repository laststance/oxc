use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::estree_nodes::{is_function, parent},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoReturnAwait;

/// Whether the function handles an error that this node throws.
fn has_error_handler(node: NodeId, ctx: &LintContext) -> bool {
    let nodes = ctx.nodes();
    let mut current = nodes.get_node(node);
    while !is_function(current.kind()) && !matches!(current.kind(), AstKind::Program(_)) {
        let around = nodes.parent_node(current.id());
        if let AstKind::TryStatement(statement) = around.kind() {
            let span = current.span();
            let is_caught = match current.kind() {
                AstKind::BlockStatement(_) => span == statement.block.span,
                // An error in `catch` only stays inside if `finally` runs next
                AstKind::CatchClause(_) => statement.finalizer.is_some(),
                _ => false,
            };
            if is_caught {
                return true;
            }
        }
        current = around;
    }
    false
}

/// Whether the value of this node is what the function returns.
fn is_in_tail_call_position(node: &AstNode, ctx: &LintContext) -> bool {
    let around = parent(node.id(), ctx);
    let is_node = |expression: &Expression| expression.without_parentheses().span() == node.span();
    match around.kind() {
        AstKind::ArrowFunctionExpression(_) => true,
        AstKind::ReturnStatement(_) => !has_error_handler(around.id(), ctx),
        AstKind::ConditionalExpression(expression) => {
            (is_node(&expression.consequent) || is_node(&expression.alternate))
                && is_in_tail_call_position(around, ctx)
        }
        AstKind::LogicalExpression(expression) => {
            is_node(&expression.right) && is_in_tail_call_position(around, ctx)
        }
        AstKind::SequenceExpression(expression) => {
            expression.expressions.last().is_some_and(is_node)
                && is_in_tail_call_position(around, ctx)
        }
        _ => false,
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `return await`, unless a `try` block has to catch the error.
    ///
    /// ### Why is this bad?
    ///
    /// An async function already waits for the promise that it returns. The extra `await` used to
    /// cost time and changes nothing for the caller.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// async function foo() {
    ///   return await bar();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// async function foo() {
    ///   return bar();
    /// }
    ///
    /// async function baz() {
    ///   try {
    ///     return await bar();
    ///   } catch (error) {}
    /// }
    /// ```
    NoReturnAwait,
    eslint,
    restriction,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow unnecessary `return await`.",
);

impl Rule for NoReturnAwait {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AwaitExpression(expression) = node.kind() else { return };
        if !is_in_tail_call_position(node, ctx) || has_error_handler(node.id(), ctx) {
            return;
        }
        let diagnostic = OxcDiagnostic::warn("Redundant use of `await` on a return value.")
            .with_label(expression.span);
        let source_code = ctx.source_code();
        let [keyword, next, ..] = source_code.tokens_in(expression.span) else { return };
        // Without the keyword, `return` would end at the line break
        if !source_code.is_same_line(keyword.start(), next.start()) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let has_space = source_code.text()[keyword.end() as usize..].starts_with(' ');
        let range = Span::new(keyword.start(), keyword.end() + u32::from(has_space));
        ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
            fixer.delete_range(range).with_message("Remove redundant `await`.")
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoReturnAwait>();
}
