use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::js_number::loses_precision, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoLossOfPrecision;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows number literals that JavaScript cannot store with all of their digits.
    ///
    /// ### Why is this bad?
    ///
    /// The program calculates with another number than the one in the code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// const id = 9007199254740993;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const id = 9007199254740993n;
    /// ```
    NoLossOfPrecision,
    typescript,
    correctness,
    version = "1.100.0",
    short_description = "Disallow literal numbers that lose precision.",
);

impl Rule for NoLossOfPrecision {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NumericLiteral(literal) = node.kind() else { return };
        if loses_precision(ctx.source_range(literal.span), literal.value) {
            ctx.diagnostic(
                OxcDiagnostic::warn("This number literal will lose precision at runtime.")
                    .with_label(literal.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLossOfPrecision>();
}
