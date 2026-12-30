use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;

use crate::{
    AstNode, context::LintContext, eslint_parity::utils::eslint_blocks::can_tokens_be_adjacent,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoFloatingDecimal;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows numbers with a leading or trailing decimal point.
    ///
    /// ### Why is this bad?
    ///
    /// The point is easy to miss, or to take for member access.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var num = .5;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var num = 0.5;
    /// ```
    NoFloatingDecimal,
    eslint,
    suspicious,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow leading or trailing decimal points in numeric literals.",
);

impl Rule for NoFloatingDecimal {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NumericLiteral(literal) = node.kind() else { return };
        let source_code = ctx.source_code();
        let raw = source_code.text_of(literal.span);

        if raw.starts_with('.') {
            let with_zero = format!("0{raw}");
            // `return.5` must not become `return0.5`
            let needs_space = source_code.token_before(literal.span.start).is_some_and(|before| {
                before.end() == literal.span.start
                    && !can_tokens_be_adjacent(
                        before.kind(),
                        source_code.value(before),
                        Some(Kind::Decimal),
                        &with_zero,
                    )
            });
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A leading decimal point can be confused with a dot.")
                    .with_label(literal.span),
                |fixer| {
                    fixer.insert_text_before_range(
                        literal.span,
                        if needs_space { " 0" } else { "0" },
                    )
                },
            );
        }
        if raw.find('.') == Some(raw.len() - 1) {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("A trailing decimal point can be confused with a dot.")
                    .with_label(literal.span),
                |fixer| fixer.insert_text_after_range(literal.span, "0"),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoFloatingDecimal>();
}
