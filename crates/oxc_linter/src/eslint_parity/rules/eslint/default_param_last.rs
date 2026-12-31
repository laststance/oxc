use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript_extends::check_default_param_last, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct DefaultParamLast;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires parameters with a default value to come after the required ones.
    ///
    /// ### Why is this bad?
    ///
    /// A caller can only skip a default value at the end of the list. Anywhere else the caller has
    /// to pass `undefined` to get it.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function f(a = 0, b) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function f(b, a = 0) {}
    /// ```
    DefaultParamLast,
    eslint,
    style,
    version = "1.100.0",
    short_description = "Enforce default parameters to be last.",
);

impl Rule for DefaultParamLast {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)) {
            return;
        }
        check_default_param_last(node, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultParamLast>();
}
