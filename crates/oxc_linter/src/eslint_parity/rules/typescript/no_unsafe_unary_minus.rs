use oxc_ast::{AstKind, ast::UnaryOperator};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_type_aware::checker::TypeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ts_api_utils::{is_type_flag_set, union_constituents},
        type_utils::TypeText,
        typescript::constrained_type_of,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoUnsafeUnaryMinus;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `-` in front of a value that is not a number or a bigint.
    ///
    /// ### Why is this bad?
    ///
    /// TypeScript allows it, but the result is often `NaN`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// declare const name: string;
    /// const result = -name;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// declare const count: number;
    /// const result = -count;
    /// ```
    NoUnsafeUnaryMinus,
    typescript,
    correctness,
    types,
    version = "1.100.0",
    short_description = "Require unary negation to take a number.",
);

impl Rule for NoUnsafeUnaryMinus {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::UnaryExpression(unary) = node.kind() else { return };
        if unary.operator != UnaryOperator::UnaryNegation {
            return;
        }
        let types = ctx.types();
        let ty = constrained_type_of(types, &unary.argument);
        let safe =
            TypeFlags::Any | TypeFlags::Never | TypeFlags::BigIntLike | TypeFlags::NumberLike;
        if union_constituents(&ty).iter().all(|part| is_type_flag_set(*part, safe)) {
            return;
        }
        let text = types.checker().type_text(ty);
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "Argument of unary negation should be assignable to number | bigint but is {text} instead."
            ))
            .with_label(unary.span),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnsafeUnaryMinus>();
}
