use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_syntax::operator::BinaryOperator;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::ast_utils::equal_tokens, rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoSelfCompare;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a comparison of a value with itself.
    ///
    /// ### Why is this bad?
    ///
    /// It is often a typo. To test for `NaN`, `Number.isNaN` says what is meant.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (x === x) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (x === y) {}
    /// ```
    NoSelfCompare,
    eslint,
    pedantic,
    tokens,
    version = "1.100.0",
    short_description = "Disallow comparisons where both sides are exactly the same.",
);

impl Rule for NoSelfCompare {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::BinaryExpression(binary) = node.kind() else { return };
        if !matches!(
            binary.operator,
            BinaryOperator::StrictEquality
                | BinaryOperator::Equality
                | BinaryOperator::StrictInequality
                | BinaryOperator::Inequality
                | BinaryOperator::GreaterThan
                | BinaryOperator::LessThan
                | BinaryOperator::GreaterEqualThan
                | BinaryOperator::LessEqualThan
        ) {
            return;
        }
        let source_code = ctx.source_code();
        let left = binary.left.without_parentheses().span();
        let right = binary.right.without_parentheses().span();
        if equal_tokens(&source_code, left, right, ctx.source_type().is_typescript()) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Comparing to itself is potentially pointless.")
                    .with_label(binary.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSelfCompare>();
}
