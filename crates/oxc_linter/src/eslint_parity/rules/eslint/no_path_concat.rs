use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::estree_nodes::identifier_name, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoPathConcat;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows adding strings to `__dirname` and `__filename`.
    ///
    /// ### Why is this bad?
    ///
    /// Windows separates folders with a backslash, so a path glued together with `/` can be wrong
    /// there. `path.join()` picks the right separator.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var fullPath = __dirname + "/foo.js";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var fullPath = path.join(__dirname, "foo.js");
    /// ```
    NoPathConcat,
    eslint,
    restriction,
    version = "1.100.0",
    short_description = "Disallow string concatenation with `__dirname` and `__filename`.",
);

impl Rule for NoPathConcat {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(expression) = node.kind() else { return };
        if expression.operator == BinaryOperator::Addition
            && [&expression.left, &expression.right]
                .into_iter()
                .any(|side| matches!(identifier_name(side), Some("__dirname" | "__filename")))
        {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Use path.join() or path.resolve() instead of + to create paths.",
                )
                .with_label(expression.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPathConcat>();
}
