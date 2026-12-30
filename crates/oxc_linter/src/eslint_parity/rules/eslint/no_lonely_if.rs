use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{eslint_blocks::has_unsafe_if, js_text::js_trim},
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoLonelyIf;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an `if` as the only statement of an `else` block.
    ///
    /// ### Why is this bad?
    ///
    /// `else if` says the same with one level less.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (a) {
    /// } else {
    ///     if (b) {}
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (a) {
    /// } else if (b) {}
    /// ```
    NoLonelyIf,
    eslint,
    pedantic,
    tokens,
    fix,
    version = "1.100.0",
    short_description = "Disallow `if` statements as the only statement in `else` blocks.",
);

impl Rule for NoLonelyIf {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::IfStatement(statement) = node.kind() else { return };
        // The only statement of a block that is the `else` of another `if`
        let around = ctx.nodes().parent_node(node.id());
        let AstKind::BlockStatement(block) = around.kind() else { return };
        let [only] = block.body.as_slice() else { return };
        let AstKind::IfStatement(outer) = ctx.nodes().parent_kind(around.id()) else { return };
        if outer.alternate.as_ref().map(GetSpan::span) != Some(block.span) {
            return;
        }
        let source_code = ctx.source_code();
        // An `else` behind the block would move to the inner `if` without the braces
        if has_unsafe_if(only)
            && source_code
                .token_after(block.span.end)
                .is_some_and(|token| token.kind() == Kind::Else)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("Unexpected if as the only statement in an else block.")
                .with_label(statement.span);

        let close = block.span.end - 1;
        // Comments would get lost
        let has_text_around =
            !js_trim(ctx.source_range(Span::new(block.span.start + 1, statement.span.start)))
                .is_empty()
                || !js_trim(ctx.source_range(Span::new(statement.span.end, close))).is_empty();
        // Without braces and `;`, the next line could join the statement
        let consequent = statement.consequent.span();
        let joins_next_line = !matches!(statement.consequent, Statement::BlockStatement(_))
            && source_code.last_token(consequent).is_some_and(|last| {
                let last = source_code.value(last);
                last != ";"
                    && source_code.token_after(block.span.end).is_some_and(|next| {
                        source_code.is_same_line(consequent.end, next.start())
                            || source_code.value(next).starts_with(['(', '[', '/', '+', '`', '-'])
                            || matches!(last, "++" | "--")
                    })
            });
        if has_text_around || joins_next_line {
            ctx.diagnostic(diagnostic);
            return;
        }
        let is_glued = source_code
            .token_before(block.span.start)
            .is_some_and(|else_keyword| else_keyword.end() == block.span.start);
        let space = if is_glued { " " } else { "" };
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.replace(block.span, format!("{space}{}", ctx.source_range(statement.span)))
        });
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoLonelyIf>();
}
