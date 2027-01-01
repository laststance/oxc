use oxc_ast::{
    AstKind,
    ast::{Declaration, Expression, Statement, VariableDeclarationKind},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct VarsOnTop;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires `var` declarations at the top of their function or file.
    ///
    /// ### Why is this bad?
    ///
    /// A `var` belongs to the whole function, wherever it is written. At the top, the code says so.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function foo() {
    ///   if (bar) {
    ///     var first = 1;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo() {
    ///   var first;
    ///   if (bar) {
    ///     first = 1;
    ///   }
    /// }
    /// ```
    VarsOnTop,
    eslint,
    style,
    version = "1.100.0",
    short_description =
        "Require `var` declarations be placed at the top of their containing scope.",
);

/// Matches `"use strict";`, also in parentheses, and `import` declarations.
fn is_prologue(statement: &Statement) -> bool {
    match statement {
        Statement::ExpressionStatement(statement) => {
            matches!(statement.expression.without_parentheses(), Expression::StringLiteral(_))
        }
        Statement::ImportDeclaration(_) => true,
        _ => false,
    }
}

fn is_declaration_of_variables(statement: &Statement) -> bool {
    match statement {
        Statement::VariableDeclaration(_) => true,
        Statement::ExportDeclaration(export) => {
            matches!(export.declaration, Declaration::VariableDeclaration(_))
        }
        _ => false,
    }
}

/// Whether only declarations of variables come before the statement at `span`.
///
/// @param `skips_prologue` - Whether directives and imports may come first.
fn is_on_top(span: Span, statements: &[Statement], skips_prologue: bool) -> bool {
    statements
        .iter()
        .skip_while(|statement| skips_prologue && is_prologue(statement))
        .take_while(|statement| is_declaration_of_variables(statement))
        .any(|statement| statement.span() == span)
}

impl Rule for VarsOnTop {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if declaration.kind != VariableDeclarationKind::Var {
            return;
        }
        let mut statement = node;
        let mut around = ctx.nodes().parent_node(node.id());
        // An exported declaration counts, and is reported, with its `export`
        let is_exported = matches!(around.kind(), AstKind::ExportDeclaration(_));
        if is_exported {
            statement = around;
            around = ctx.nodes().parent_node(around.id());
        }
        let span = statement.span();
        let on_top = match around.kind() {
            AstKind::Program(program) => is_on_top(span, &program.body, true),
            AstKind::FunctionBody(body) => is_on_top(span, &body.statements, true),
            AstKind::StaticBlock(block) => is_on_top(span, &block.body, false),
            AstKind::TSModuleBlock(block) if is_exported => is_on_top(span, &block.body, true),
            // Only `tsc` reports an `export` in a block
            AstKind::BlockStatement(block) if is_exported => is_on_top(span, &block.body, true),
            _ => false,
        };
        if !on_top {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "All 'var' declarations must be at the top of the function scope.",
                )
                .with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<VarsOnTop>();
}
