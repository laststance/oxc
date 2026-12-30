use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoOctal;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows number literals that start with `0` and another digit.
    ///
    /// ### Why is this bad?
    ///
    /// JavaScript reads `071` as octal, so its value is 57 and not 71. A leading zero is easy to
    /// miss, and strict mode code cannot use this form at all.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var num = 071;
    /// var result = 5 + 07;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var num = "071";
    /// var result = 5 + 0o7;
    /// ```
    NoOctal,
    eslint,
    correctness,
    version = "1.100.0",
    short_description = "Disallow octal literals.",
);

impl Rule for NoOctal {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NumericLiteral(literal) = node.kind() else { return };
        let raw = ctx.source_range(literal.span).as_bytes();
        if raw[0] == b'0' && raw.get(1).is_some_and(u8::is_ascii_digit) {
            ctx.diagnostic(
                OxcDiagnostic::warn("Octal literals should not be used.").with_label(literal.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoOctal>();
}
