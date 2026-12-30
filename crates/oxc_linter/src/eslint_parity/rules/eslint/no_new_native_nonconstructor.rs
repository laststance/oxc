use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{
            is_global_reference, is_start_of_expression_statement, needs_preceding_semicolon,
        },
        eslint_blocks::is_parenthesised,
    },
    fixer::RuleFixer,
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoNewNativeNonconstructor;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `new` with `Symbol` and `BigInt`.
    ///
    /// ### Why is this bad?
    ///
    /// They are not constructors, so `new` throws a `TypeError`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// var foo = new Symbol("foo");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = Symbol("foo");
    /// ```
    NoNewNativeNonconstructor,
    eslint,
    correctness,
    tokens,
    suggestion,
    version = "1.100.0",
    short_description = "Disallow `new` operators with global non-constructor functions.",
);

impl Rule for NoNewNativeNonconstructor {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::NewExpression(expression) = node.kind() else { return };
        let Expression::Identifier(id) = expression.callee.without_parentheses() else { return };
        let name = id.name.as_str();
        if !matches!(name, "Symbol" | "BigInt")
            || !is_global_reference(ctx.scope_manager(), name, id.node_id())
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn(format!("`{name}` cannot be called as a constructor."))
                .with_label(id.span);

        let source_code = ctx.source_code();
        let span = expression.span;
        // `new` is the first token
        let new_end = span.start + 3;
        let Some(after_new) = source_code.token_or_comment_after(new_end) else { return };
        let is_comment =
            source_code.token_after(new_end).is_none_or(|token| token.start() != after_new.start);
        // The original has no fix for a comment that a line break separates from the name
        if is_comment && !source_code.is_same_line(new_end, id.span.start) {
            ctx.diagnostic(diagnostic);
            return;
        }
        let needs_semicolon = is_parenthesised(&source_code, id.span)
            && is_start_of_expression_statement(node, ctx)
            && needs_preceding_semicolon(span, ctx);
        // Without any `()` the call needs one
        let has_call_parentheses = !expression.arguments.is_empty()
            || source_code.last_token(span).is_some_and(|last| {
                last.kind() == Kind::RParen
                    && source_code
                        .token_before(last.start())
                        .is_some_and(|token| token.kind() == Kind::LParen)
            });
        let mut replacement = String::from(if needs_semicolon { ";" } else { "" });
        replacement.push_str(ctx.source_range(Span::new(after_new.start, span.end)));
        if !has_call_parentheses {
            replacement.push_str("()");
        }
        let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
        ctx.diagnostic_with_suggestions(
            diagnostic,
            [fixer.replace(span, replacement).with_message("Remove `new`.")],
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoNewNativeNonconstructor>();
}
