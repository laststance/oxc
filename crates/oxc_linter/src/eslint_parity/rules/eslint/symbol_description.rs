use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::is_global_reference,
        estree_nodes::{is_expression, parent},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct SymbolDescription;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a description for `Symbol()`.
    ///
    /// ### Why is this bad?
    ///
    /// The description names the symbol in error messages and in the debugger.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const foo = Symbol();
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const foo = Symbol("some description");
    /// ```
    SymbolDescription,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Require symbol descriptions.",
);

impl Rule for SymbolDescription {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::IdentifierReference(id) = node.kind() else { return };
        if id.name != "Symbol" {
            return;
        }
        let AstKind::CallExpression(call) = parent(node.id(), ctx).kind() else { return };
        if call.arguments.is_empty()
            && is_expression(&call.callee, node.id())
            && is_global_reference(ctx.scope_manager(), "Symbol", node.id())
        {
            ctx.diagnostic(
                OxcDiagnostic::warn("Expected Symbol to have a description.").with_label(call.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SymbolDescription>();
}
