use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_a::{
        is_global_reference, skip_chain_to_member, static_member_name,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNewFunc;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the `Function` constructor, also through `call`, `apply` and `bind`.
    ///
    /// ### Why is this bad?
    ///
    /// It makes a function from text, which has the problems of `eval`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var x = new Function("a", "b", "return a + b");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var x = function (a, b) {
    ///     return a + b;
    /// };
    /// ```
    NoNewFunc,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Disallow `new` operators with the `Function` object.",
);

impl Rule for NoNewFunc {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (callee, is_call, span) = match node.kind() {
            AstKind::CallExpression(call) => (&call.callee, true, call.span),
            AstKind::NewExpression(expression) => (&expression.callee, false, expression.span),
            _ => return,
        };
        // `Function()` and `new Function()`, or a call of `Function.call`, `.apply` or `.bind`
        let function = match callee.without_parentheses() {
            Expression::Identifier(id) => id,
            callee => {
                let Some(member) = skip_chain_to_member(callee).filter(|_| is_call) else {
                    return;
                };
                let Expression::Identifier(id) = member.object().without_parentheses() else {
                    return;
                };
                if !matches!(static_member_name(member).as_deref(), Some("apply" | "bind" | "call"))
                {
                    return;
                }
                id
            }
        };
        if function.name != "Function"
            || !is_global_reference(ctx.scope_manager(), "Function", function.node_id())
        {
            return;
        }
        ctx.diagnostic(OxcDiagnostic::warn("The Function constructor is eval.").with_label(span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNewFunc>();
}
