use oxc_ast::{
    AstKind,
    ast::{ForStatementLeft, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::is_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAwaitInLoop;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `await` inside of loops.
    ///
    /// ### Why is this bad?
    ///
    /// Each round waits for the one before it. Work that does not depend on the last round can run
    /// at the same time with `Promise.all`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// async function f(things) {
    ///   for (const thing of things) {
    ///     await handle(thing);
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// async function f(things) {
    ///   await Promise.all(things.map(handle));
    /// }
    /// ```
    NoAwaitInLoop,
    eslint,
    perf,
    version = "1.100.0",
    short_description = "Disallow `await` inside of loops.",
);

/// Whether the child runs once per round of the loop around it.
fn is_looped(child: NodeId, parent: AstKind) -> bool {
    match parent {
        AstKind::ForStatement(statement) => {
            statement.test.as_ref().is_some_and(|test| test.node_id() == child)
                || statement.update.as_ref().is_some_and(|update| update.node_id() == child)
                || statement.body.node_id() == child
        }
        AstKind::ForOfStatement(statement) => {
            statement.body.node_id() == child || is_await_using(&statement.left, child)
        }
        AstKind::ForInStatement(statement) => {
            statement.body.node_id() == child || is_await_using(&statement.left, child)
        }
        AstKind::WhileStatement(statement) => {
            statement.test.node_id() == child || statement.body.node_id() == child
        }
        AstKind::DoWhileStatement(statement) => {
            statement.test.node_id() == child || statement.body.node_id() == child
        }
        _ => false,
    }
}

/// Whether the child is the `await using` declaration of the loop.
fn is_await_using(left: &ForStatementLeft, child: NodeId) -> bool {
    matches!(
        left,
        ForStatementLeft::VariableDeclaration(declaration)
            if declaration.kind == VariableDeclarationKind::AwaitUsing
                && declaration.node_id() == child
    )
}

impl Rule for NoAwaitInLoop {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let awaits = match node.kind() {
            AstKind::AwaitExpression(_) => true,
            AstKind::ForOfStatement(statement) => statement.r#await,
            AstKind::VariableDeclaration(declaration) => {
                declaration.kind == VariableDeclarationKind::AwaitUsing
            }
            _ => return,
        };
        if !awaits {
            return;
        }
        let mut child = node.id();
        for parent in ctx.nodes().ancestors(node.id()) {
            let kind = parent.kind();
            // `for await` is meant to wait in every round
            if is_function(kind)
                || matches!(kind, AstKind::ForOfStatement(statement) if statement.r#await)
            {
                return;
            }
            if is_looped(child, kind) {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Unexpected `await` inside a loop.")
                        .with_label(node.span()),
                );
                return;
            }
            child = parent.id();
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAwaitInLoop>();
}
