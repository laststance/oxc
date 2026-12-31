use oxc_ast::{AstKind, ast::ArrayExpressionElement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::GetSpan;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoSparseArrays;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows array literals with holes, which come from two commas in a row.
    ///
    /// ### Why is this bad?
    ///
    /// `[1, , 2]` has three elements, but methods such as `forEach` skip the hole. Often the second
    /// comma is a typo.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const items = [,];
    /// const colors = ["red",, "blue"];
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const items = [];
    /// const colors = ["red", "blue"];
    /// ```
    NoSparseArrays,
    eslint,
    correctness,
    tokens,
    version = "1.100.0",
    short_description = "Disallow sparse arrays.",
);

impl Rule for NoSparseArrays {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ArrayExpression(array) = node.kind() else { return };
        if !array.elements.iter().any(ArrayExpressionElement::is_elision) {
            return;
        }
        let source_code = ctx.source_code();
        // Where the search for the next comma starts
        let mut position = array.span.start + 1;
        for (index, element) in array.elements.iter().enumerate() {
            let is_hole = element.is_elision();
            if !is_hole {
                if index == array.elements.len() - 1 {
                    return;
                }
                position = element.span().end;
            }
            let comma: Option<&Token> = source_code.token_after_of(position, Kind::Comma);
            let Some(comma) = comma else { return };
            position = comma.end();
            if is_hole {
                ctx.diagnostic(
                    OxcDiagnostic::warn("Unexpected comma in middle of array.")
                        .with_label(comma.span()),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSparseArrays>();
}
