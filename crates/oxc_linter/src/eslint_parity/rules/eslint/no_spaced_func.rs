use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{AstNode, context::LintContext, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NoSpacedFunc;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows space between a function and the `(` that calls it.
    ///
    /// ### Why is this bad?
    ///
    /// A space there makes a call look like two separate expressions.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// fn ();
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// fn();
    /// ```
    NoSpacedFunc,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Disallow spacing between function identifiers and their applications.",
);

impl Rule for NoSpacedFunc {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (span, callee) = match node.kind() {
            AstKind::CallExpression(call) => (call.span, &call.callee),
            AstKind::NewExpression(new) => (new.span, &new.callee),
            _ => return,
        };
        let source_code = ctx.source_code();
        // ESTree has no parentheses node, so the callee ends before the `)`
        let Some(last) = source_code.last_token(callee.without_parentheses().span()) else {
            return;
        };
        let mut previous = last;
        let mut paren = source_code.token_after(last.end());
        while let Some(token) =
            paren.filter(|token| token.end() < span.end && token.kind() != Kind::LParen)
        {
            previous = token;
            paren = source_code.token_after(token.end());
        }
        let Some(paren) = paren.filter(|token| token.end() < span.end) else { return };
        if source_code.is_space_between(previous.end(), paren.start()) {
            let gap = Span::new(previous.end(), paren.start());
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Unexpected space between function name and paren.")
                    .with_label(last.span()),
                |fixer| fixer.delete_range(gap),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSpacedFunc>();
}
