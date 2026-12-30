use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::identifier_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoBufferConstructor;



declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `Buffer()` and `new Buffer()`.
    ///
    /// ### Why is this bad?
    ///
    /// What the `Buffer` constructor does depends on the type of its argument, which has led to
    /// security problems. Node.js deprecated it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// new Buffer(5);
    /// Buffer([1, 2, 3]);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Buffer.alloc(5);
    /// Buffer.from([1, 2, 3]);
    /// ```
    NoBufferConstructor,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow use of the `Buffer()` constructor.",
);

impl Rule for NoBufferConstructor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (callee, name, span) = match node.kind() {
            AstKind::CallExpression(call) => (&call.callee, "Buffer()", call.span),
            AstKind::NewExpression(new) => (&new.callee, "new Buffer()", new.span),
            _ => return,
        };
        if identifier_name(callee) == Some("Buffer") {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "{name} is deprecated. Use Buffer.from(), Buffer.alloc(), or Buffer.allocUnsafe() instead."
                ))
                .with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoBufferConstructor>();
}
