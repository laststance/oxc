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
    /// Requires default and optional parameters to come last.
    ///
    /// ### Why is this bad?
    ///
    /// A caller cannot leave out a parameter that a required one follows.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function f(a = 0, b: number) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function f(a: number, b = 0) {}
    /// ```
    DefaultParamLast,
    typescript,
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
