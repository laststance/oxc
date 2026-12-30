use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{AstNode, context::LintContext, eslint_parity::SourceCode, rule::Rule};

#[derive(Debug, Default, Clone)]
pub struct NewlineBeforeReturn;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires a blank line before `return`, unless it is the first statement of its block.
    ///
    /// ### Why is this bad?
    ///
    /// The blank line makes the point where a function leaves easy to find.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function double(value) {
    ///   const result = value * 2;
    ///   return result;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function double(value) {
    ///   const result = value * 2;
    ///
    ///   return result;
    /// }
    /// ```
    NewlineBeforeReturn,
    eslint,
    style,
    tokens,
    fix = fix,
    version = "1.100.0",
    short_description = "Require an empty line before `return` statements.",
);

impl Rule for NewlineBeforeReturn {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ReturnStatement(statement) = node.kind() else { return };
        let span = statement.span;
        let source_code = ctx.source_code();
        if is_first_statement(node, span, &source_code, ctx)
            || has_blank_line_before(span, &source_code)
        {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("Expected newline before return statement.").with_label(span);
        let Some(token) = source_code.token_before(span.start) else {
            ctx.diagnostic(diagnostic);
            return;
        };
        // With comments before it, a fix is only safe if they end on the line of the last token
        let can_fix = source_code.comments_before(span.start).last().is_none_or(|comment| {
            source_code.is_same_line(comment.span.end, token.end())
                && !source_code.is_same_line(comment.span.end, span.start)
        });
        if !can_fix {
            ctx.diagnostic(diagnostic);
            return;
        }
        let text = if source_code.is_same_line(span.start, token.end()) { "\n\n" } else { "\n" };
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(Span::empty(span.start), text));
    }
}

/// Whether no other statement comes before it in its block.
fn is_first_statement<'a>(
    node: &AstNode<'a>,
    span: Span,
    source_code: &SourceCode,
    ctx: &LintContext<'a>,
) -> bool {
    let is_first = |first: Option<Span>| first == Some(span);
    let follows = |kinds: &[Kind]| {
        source_code.token_before(span.start).is_some_and(|token| kinds.contains(&token.kind()))
    };
    let first_of =
        |statements: &[oxc_ast::ast::Statement]| statements.first().map(oxc_span::GetSpan::span);
    match ctx.nodes().parent_kind(node.id()) {
        AstKind::Program(program) => {
            program.directives.is_empty() && is_first(first_of(&program.body))
        }
        // In ESTree, directives are part of the body
        AstKind::FunctionBody(body) => {
            body.directives.is_empty() && is_first(first_of(&body.statements))
        }
        AstKind::BlockStatement(block) => is_first(first_of(&block.body)),
        AstKind::StaticBlock(block) => is_first(first_of(&block.body)),
        AstKind::TSModuleBlock(block) => {
            block.directives.is_empty() && is_first(first_of(&block.body))
        }
        AstKind::ForStatement(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::WhileStatement(_)
        | AstKind::DoWhileStatement(_)
        | AstKind::WithStatement(_)
        | AstKind::LabeledStatement(_) => true,
        AstKind::IfStatement(_) => follows(&[Kind::Else, Kind::RParen]),
        AstKind::SwitchCase(_) => follows(&[Kind::Colon]),
        _ => follows(&[Kind::RParen]),
    }
}

fn has_blank_line_before(span: Span, source_code: &SourceCode) -> bool {
    let line = source_code.line_of(span.start) + 1;
    // Lines count from 1, and 0 stands for the start of the file
    let line_before = source_code
        .token_before(span.start)
        .map_or(0, |token| source_code.line_of(token.end()) + 1);
    let comments_from = source_code.token_before(span.start).map_or(0, |token| token.end());
    let comment_lines: isize = source_code
        .comment_spans()
        .filter(|comment| comment.start >= comments_from && comment.end <= span.start)
        .map(|comment| {
            let start = source_code.line_of(comment.start) + 1;
            let end = source_code.line_of(comment.end) + 1;
            // A block comment counts all its lines
            let mut lines = if source_code.text_of(comment).starts_with("/*") {
                1 + (end - start).cast_signed()
            } else {
                1
            };
            // A line that also holds code is not counted twice
            if start == line_before {
                lines -= 1;
            }
            if end == line {
                lines -= 1;
            }
            lines
        })
        .sum();
    line.cast_signed() - line_before.cast_signed() - comment_lines > 1
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewlineBeforeReturn>();
}
