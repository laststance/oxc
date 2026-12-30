use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_a::is_global_reference, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoAsyncPromiseExecutor;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an `async` function as the executor of `new Promise`.
    ///
    /// ### Why is this bad?
    ///
    /// An error that the `async` executor throws is lost, and the promise never rejects.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// new Promise(async (resolve, reject) => {});
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// new Promise((resolve, reject) => {});
    /// ```
    NoAsyncPromiseExecutor,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow using an async function as a `Promise` executor.",
);

impl Rule for NoAsyncPromiseExecutor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NewExpression(expression) = node.kind() else { return };
        let Expression::Identifier(callee) = expression.callee.without_parentheses() else {
            return;
        };
        if callee.name != "Promise" {
            return;
        }
        let Some(executor) = expression.arguments.first().and_then(|first| first.as_expression())
        else {
            return;
        };
        let executor = executor.without_parentheses();
        let is_async = match executor {
            Expression::ArrowFunctionExpression(function) => function.r#async,
            Expression::FunctionExpression(function) => function.r#async,
            _ => false,
        };
        if is_async && is_global_reference(ctx.scope_manager(), "Promise", callee.node_id()) {
            // The `async` keyword is where the function starts
            ctx.diagnostic(
                OxcDiagnostic::warn("Promise executor functions should not be async.")
                    .with_label(Span::sized(executor.span().start, 5)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAsyncPromiseExecutor>();
}
