use oxc_ast::{AstKind, ast::FunctionType};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext,
    eslint_parity::utils::typescript_extends::misplaced_default_params, rule::Rule,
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
        let params = match node.kind() {
            AstKind::ArrowFunctionExpression(arrow) => &arrow.params,
            AstKind::Function(function)
                if matches!(
                    function.r#type,
                    FunctionType::FunctionDeclaration | FunctionType::FunctionExpression
                ) =>
            {
                &function.params
            }
            _ => return,
        };
        for span in misplaced_default_params(params, true) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Default parameters should be last.").with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<DefaultParamLast>();
}
