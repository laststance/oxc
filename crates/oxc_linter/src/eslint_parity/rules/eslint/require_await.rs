use oxc_ast::{
    AstKind,
    ast::{
        ArrowFunctionExpression, AwaitExpression, ForOfStatement, Function, VariableDeclaration,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_syntax::scope::ScopeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{function_head_span, upper_case_function_name},
        automatic_semicolons::{is_start_of_expression_statement, needs_preceding_semicolon},
        estree_nodes::{is_function, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct RequireAwait;

/// Looks for an `await` that belongs to the function that it walks.
struct AwaitFinder {
    found: bool,
}

impl<'a> Visit<'a> for AwaitFinder {
    fn visit_await_expression(&mut self, _expression: &AwaitExpression<'a>) {
        self.found = true;
    }

    fn visit_for_of_statement(&mut self, statement: &ForOfStatement<'a>) {
        self.found |= statement.r#await;
        walk::walk_for_of_statement(self, statement);
    }

    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        self.found |= declaration.kind.is_await_using();
        walk::walk_variable_declaration(self, declaration);
    }

    // A nested function keeps its own `await`
    fn visit_function(&mut self, _function: &Function<'a>, _flags: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _arrow: &ArrowFunctionExpression<'a>) {}
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `async` functions that have no `await`.
    ///
    /// ### Why is this bad?
    ///
    /// Such a function often lacks an `await`, or need not be `async`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// async function foo() {
    ///   doSomething();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// async function foo() {
    ///   await doSomething();
    /// }
    /// ```
    RequireAwait,
    eslint,
    pedantic,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow async functions which have no `await` expression.",
);

/// Whether the function is async, has code, and never waits.
fn lacks_await(node: &AstNode) -> bool {
    let mut finder = AwaitFinder { found: false };
    match node.kind() {
        AstKind::Function(function) => {
            let Some(body) = &function.body else { return false };
            if !function.r#async
                || function.generator
                || (body.directives.is_empty() && body.statements.is_empty())
            {
                return false;
            }
            finder.visit_formal_parameters(&function.params);
            finder.visit_function_body(body);
        }
        AstKind::ArrowFunctionExpression(arrow) => {
            let is_empty = arrow
                .body
                .as_function_body()
                .is_some_and(|body| body.directives.is_empty() && body.statements.is_empty());
            if !arrow.r#async || is_empty {
                return false;
            }
            finder.visit_formal_parameters(&arrow.params);
            finder.visit_arrow_function_body(&arrow.body);
        }
        _ => return false,
    }
    !finder.found
}

/// Reports the function, and suggests to take the `async` away.
fn report<'a>(node: &AstNode<'a>, ctx: &LintContext<'a>) {
    let source_code = ctx.source_code();
    let around = parent(node.id(), ctx);
    // The keyword of a method is outside of its function
    let holder = match around.kind() {
        AstKind::MethodDefinition(_) | AstKind::ObjectMethodProperty(_) => around,
        _ => node,
    };
    let diagnostic = OxcDiagnostic::warn(format!(
        "{} has no 'await' expression.",
        upper_case_function_name(node, ctx)
    ))
    .with_label(function_head_span(node, ctx));
    let Some(keyword) = source_code
        .tokens_in(holder.span())
        .iter()
        .find(|token| source_code.value(token) == "async")
    else {
        ctx.diagnostic(diagnostic);
        return;
    };
    ctx.diagnostic_with_suggestion(diagnostic, |fixer| {
        let end = source_code
            .token_or_comment_after(keyword.end())
            .map_or(keyword.end(), |next| next.start);
        // Without `async`, the line before can go on into this one
        let needs_semicolon = source_code.token_after(keyword.end()).is_some_and(|next| {
            let text = source_code.value(next);
            let in_class = matches!(holder.kind(), AstKind::MethodDefinition(_))
                && matches!(text, "[" | "*" | "in" | "instanceof")
                && next.kind() != Kind::Str;
            (next.kind() == Kind::LParen && is_start_of_expression_statement(holder, ctx))
                || in_class
        }) && needs_preceding_semicolon(holder.span(), ctx);
        let text = if needs_semicolon { ";" } else { "" };
        fixer.replace(Span::new(keyword.start(), end), text).with_message("Remove 'async'.")
    });
}

impl Rule for RequireAwait {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)) {
            return;
        }
        if is_function(node.kind()) && lacks_await(node) {
            report(node, ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<RequireAwait>();
}
