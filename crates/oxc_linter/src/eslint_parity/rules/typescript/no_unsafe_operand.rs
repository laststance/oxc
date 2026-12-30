use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::is_intrinsic_error_type,
        type_utils::is_type_any_type,
        typescript::{constrained_type_at, get_checked_operands},
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeOperand;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows calculating with a value of type `any`, and comparing its size.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript checks nothing about such a value. If it is no number, the result is `NaN`, and a
    /// comparison is `false`, without an error.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const price: any;
    /// const total = price * 2;
    /// const isCheap = price < 10;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const price: number;
    /// const total = price * 2;
    /// const isCheap = price < 10;
    /// ```
    NoUnsafeOperand,
    typescript,
    nursery,
    types,
    version = "1.100.0",
    short_description =
        "Disallow arithmetic, bitwise, and relational operations on a value with type `any`.",
);

impl Rule for NoUnsafeOperand {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let Some((operator, operands)) = get_checked_operands(node.kind()) else { return };
        for operand in operands {
            let ty = constrained_type_at(ctx.types(), operand);
            if !is_type_any_type(ty) {
                continue;
            }
            let message = if is_intrinsic_error_type(ty) {
                format!(
                    "Unsafe operand of the `{operator}` operator. Its type could not be resolved."
                )
            } else {
                format!("Unsafe `any` typed operand of the `{operator}` operator.")
            };
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(operand.span()));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeOperand>();
}
