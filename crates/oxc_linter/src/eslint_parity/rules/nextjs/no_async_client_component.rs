use oxc_ast::ast::{
    BindingPattern, ExportDefaultDeclarationKind, Expression, Function, FunctionType, Program,
    Statement, VariableDeclaration, VariableDeclarator,
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoAsyncClientComponent;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an `async` default export in a file with `'use client'`.
    ///
    /// ### Why is this bad?
    ///
    /// React cannot render an `async` component in the browser.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```jsx
    /// 'use client'
    /// export default async function Page() { return <div /> }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```jsx
    /// 'use client'
    /// export default function Page() { return <div /> }
    /// ```
    NoAsyncClientComponent,
    nextjs,
    correctness,
    version = "1.100.0",
    short_description = "Disallow `async` client components.",
);

impl Rule for NoAsyncClientComponent {
    fn run_once(&self, ctx: &LintContext<'_>) {
        let program = ctx.nodes().program();
        // Oxc keeps the directive prologue apart, ESTree does not
        let mut is_client =
            program.directives.iter().any(|directive| directive.expression.value == "use client");
        for statement in &program.body {
            match statement {
                // The string counts wherever it stands
                Statement::ExpressionStatement(expression) => {
                    is_client |= matches!(expression.expression.without_parentheses(),
                        Expression::StringLiteral(literal) if literal.value == "use client");
                }
                Statement::ExportDefaultDeclaration(export) if is_client => {
                    match &export.declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                            // The original throws without a name
                            if is_async_declaration(function)
                                && function.id.as_ref().is_some_and(|id| is_capitalized(&id.name))
                            {
                                report(export.span, ctx);
                            }
                        }
                        declaration => {
                            if let Some(Expression::Identifier(name)) =
                                declaration.as_expression().map(Expression::without_parentheses)
                                && is_capitalized(&name.name)
                            {
                                check_declaration(program, &name.name, ctx);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// `block.declaration.type === 'FunctionDeclaration' && block.declaration.async`.
fn is_async_declaration(function: &Function<'_>) -> bool {
    function.r#type == FunctionType::FunctionDeclaration && function.r#async
}

fn is_capitalized(name: &str) -> bool {
    name.starts_with(|first: char| first.is_ascii_uppercase())
}

/// Reports the top level declaration of `name`, if it is `async`. An exported one does not count.
fn check_declaration(program: &Program<'_>, name: &str, ctx: &LintContext<'_>) {
    for statement in &program.body {
        match statement {
            Statement::FunctionDeclaration(function)
                if function.r#type == FunctionType::FunctionDeclaration
                    && function.id.as_ref().is_some_and(|id| id.name == name) =>
            {
                if function.r#async {
                    report(function.span, ctx);
                }
                return;
            }
            Statement::VariableDeclaration(declaration) => {
                if let Some(declarator) = declarator_of(declaration, name) {
                    if matches!(
                        declarator.init.as_ref().map(Expression::without_parentheses),
                        Some(Expression::ArrowFunctionExpression(arrow)) if arrow.r#async
                    ) {
                        report(declaration.span, ctx);
                    }
                    return;
                }
            }
            _ => {}
        }
    }
}

fn declarator_of<'a, 'b>(
    declaration: &'b VariableDeclaration<'a>,
    name: &str,
) -> Option<&'b VariableDeclarator<'a>> {
    declaration.declarations.iter().find(|declarator| {
        matches!(&declarator.id, BindingPattern::BindingIdentifier(id) if id.name == name)
    })
}

fn report(span: Span, ctx: &LintContext<'_>) {
    ctx.diagnostic(
        OxcDiagnostic::warn(
            "Prevent Client Components from being async functions. See: https://nextjs.org/docs/messages/no-async-client-component",
        )
        .with_label(span),
    );
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoAsyncClientComponent>();
}
