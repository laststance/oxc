use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::is_function, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeFinally;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `return`, `throw`, `break` and `continue` that leave a `finally` block.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript runs `finally` before the function really returns or throws. A `return` inside of
    /// it replaces the value of `try`, and hides an error.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function load() {
    ///   try {
    ///     return read();
    ///   } finally {
    ///     return null;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function load() {
    ///   try {
    ///     return read();
    ///   } finally {
    ///     close();
    ///   }
    /// }
    /// ```
    NoUnsafeFinally,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow control flow statements in `finally` blocks.",
);

impl Rule for NoUnsafeFinally {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (name, label) = match node.kind() {
            AstKind::ReturnStatement(_) => ("ReturnStatement", None),
            AstKind::ThrowStatement(_) => ("ThrowStatement", None),
            AstKind::BreakStatement(statement) => ("BreakStatement", statement.label.as_ref()),
            AstKind::ContinueStatement(statement) => {
                ("ContinueStatement", statement.label.as_ref())
            }
            _ => return,
        };
        // Without a label, `break` and `continue` only leave the closest loop
        let stops_at_loop =
            label.is_none() && matches!(name, "BreakStatement" | "ContinueStatement");
        let stops_at_switch = label.is_none() && name == "BreakStatement";
        let mut current = node.span();
        for around in ctx.nodes().ancestor_kinds(node.id()) {
            match around {
                AstKind::TryStatement(statement)
                    if statement.finalizer.as_ref().is_some_and(|block| block.span == current) =>
                {
                    ctx.diagnostic(
                        OxcDiagnostic::warn(format!("Unsafe usage of {name}."))
                            .with_label(node.span()),
                    );
                    return;
                }
                // The target lies inside of any `finally` further out
                AstKind::LabeledStatement(statement)
                    if label.is_some_and(|label| label.name == statement.label.name) =>
                {
                    return;
                }
                AstKind::Class(_) => return,
                AstKind::SwitchStatement(_) if stops_at_switch => return,
                AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::DoWhileStatement(_)
                    if stops_at_loop =>
                {
                    return;
                }
                kind if is_function(kind) => return,
                _ => {}
            }
            current = around.span();
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeFinally>();
}
