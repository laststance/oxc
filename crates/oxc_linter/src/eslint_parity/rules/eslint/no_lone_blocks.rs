use oxc_ast::{
    AstKind,
    ast::{FunctionType, Statement},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::AstNode;

use crate::{
    context::LintContext,
    eslint_parity::utils::{estree_nodes::parent, scope_manager::ecma_version},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoLoneBlocks;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows blocks that change nothing.
    ///
    /// ### Why is this bad?
    ///
    /// A block of its own only matters for `let`, `const`, `class` and strict functions. Without
    /// one it is noise, often left over from a removed `if`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// {
    ///     foo();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// {
    ///     const x = 1;
    ///     foo(x);
    /// }
    /// ```
    NoLoneBlocks,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow unnecessary nested blocks.",
);

/// Whether a statement needs the block around it for its own scope.
fn declares_for_block(statement: &Statement, ctx: &LintContext) -> bool {
    match statement {
        Statement::VariableDeclaration(declaration) => !declaration.kind.is_var(),
        Statement::ClassDeclaration(_) => true,
        // The scope of the function counts, which `"use strict"` in its body makes strict
        Statement::FunctionDeclaration(function)
            if function.r#type == FunctionType::FunctionDeclaration =>
        {
            let scopes = ctx.scope_manager();
            scopes.scopes[scopes.scope_of(function.node_id.get(), ctx)].is_strict
        }
        _ => false,
    }
}

impl Rule for NoLoneBlocks {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BlockStatement(block) = node.kind() else { return };
        let around = parent(node.id(), ctx);
        // The body of a function is a `BlockStatement` in ESTree, and holds its directives
        let (is_nested, statements_around) = match around.kind() {
            AstKind::BlockStatement(outer) => (true, outer.body.len()),
            AstKind::FunctionBody(body) => (true, body.directives.len() + body.statements.len()),
            AstKind::StaticBlock(outer) => (true, outer.body.len()),
            AstKind::Program(_) => (false, 0),
            // The only statement of a `case` may be a block
            AstKind::SwitchCase(case) if case.consequent.len() > 1 => (false, 0),
            _ => return,
        };
        // Before ES2015 no declaration can need the block
        if ecma_version(ctx) >= 2015
            && block.body.iter().any(|statement| declares_for_block(statement, ctx))
            && !(is_nested && statements_around == 1)
        {
            return;
        }
        let message = if is_nested { "Nested block is redundant." } else { "Block is redundant." };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(block.span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLoneBlocks>();
}
