use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct BlockScopedVar;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Reports a `var` that is used outside of the block that declares it.
    ///
    /// ### Why is this bad?
    ///
    /// `var` ignores blocks, so such code works, but it reads like a mistake and is easy to break.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (ok) {
    ///   var result = 1;
    /// }
    /// use(result);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var result;
    /// if (ok) {
    ///   result = 1;
    /// }
    /// use(result);
    /// ```
    BlockScopedVar,
    eslint,
    suspicious,
    tokens,
    version = "1.100.0",
    short_description = "Enforce the use of variables within the scope they are defined.",
);

/// Whether the original counts the node as a block.
fn is_block(kind: AstKind) -> bool {
    matches!(
        kind,
        AstKind::Program(_)
            | AstKind::BlockStatement(_)
            // ESTree has a `BlockStatement` here
            | AstKind::FunctionBody(_)
            | AstKind::ForStatement(_)
            | AstKind::ForInStatement(_)
            | AstKind::ForOfStatement(_)
            | AstKind::SwitchStatement(_)
            | AstKind::CatchClause(_)
            | AstKind::StaticBlock(_)
    )
}

impl Rule for BlockScopedVar {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::VariableDeclaration(declaration) = node.kind() else { return };
        if !declaration.kind.is_var() {
            return;
        }
        let nodes = ctx.nodes();
        let Some(block) = nodes.ancestors(node.id()).find(|node| is_block(node.kind())) else {
            return;
        };
        // Everything lies inside of the program
        if matches!(block.kind(), AstKind::Program(_)) {
            return;
        }
        let block: Span = block.span();
        let scopes = ctx.scope_manager();
        for variable in scopes.declared_variables(node.id()) {
            let variable = &scopes.variables[*variable];
            let outside =
                variable.references.iter().map(|reference| &scopes.references[*reference]).filter(
                    |reference| {
                        let span = reference.identifier.span;
                        span.start < block.start || span.end > block.end
                    },
                );
            for reference in outside {
                // The first name that this declaration gives the variable
                let Some(definition) = variable
                    .defs
                    .iter()
                    .find(|definition| nodes.parent_id(definition.node) == node.id())
                else {
                    continue;
                };
                let source_code = ctx.source_code();
                let line = source_code.line_of(definition.name.start) + 1;
                let column = source_code.column_of(definition.name.start) + 1;
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "'{}' declared on line {line} column {column} is used outside of binding \
                         context.",
                        reference.identifier.name
                    ))
                    .with_label(reference.identifier.span),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<BlockScopedVar>();
}
