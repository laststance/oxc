use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::{
            eslint_tokens::{is_keyword, is_keyword_as_name},
            scope_manager::ecma_version,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NewlineAfterVar(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a blank line after `var`, `let` and `const` declarations.
    #[default]
    Always,
    /// Disallow a blank line after them.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a blank line after variable declarations.
    ///
    /// ### Why is this bad?
    ///
    /// A blank line sets declarations apart from the code that uses them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// let count = 0;
    /// run(count);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// let count = 0;
    ///
    /// run(count);
    /// ```
    NewlineAfterVar,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow an empty line after variable declarations.",
);

/// State for one file.
struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    source_code: SourceCode<'c>,
    /// Last line of the comment that starts on a line.
    comment_end_lines: FxHashMap<usize, usize>,
    ecma_version: u64,
}

impl Rule for NewlineAfterVar {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        let comment_end_lines = source_code
            .comment_spans()
            .map(|span| (source_code.line_of(span.start), source_code.line_of(span.end)))
            .collect();
        let checker =
            Checker { ctx, source_code, comment_end_lines, ecma_version: ecma_version(ctx) };
        for node in ctx.nodes() {
            if let AstKind::VariableDeclaration(declaration) = node.kind() {
                self.check(node, declaration.span, &checker);
            }
        }
    }
}

impl NewlineAfterVar {
    fn check(&self, node: &AstNode, span: Span, checker: &Checker) {
        let source_code = &checker.source_code;
        let Some(end) = source_code.last_token(span) else { return };
        // A `;` on a line of its own does not count
        let last = match source_code.token_before(end.start()) {
            Some(previous)
                if end.kind() == Kind::Semicolon
                    && !source_code.is_same_line(previous.end(), end.start()) =>
            {
                previous
            }
            _ => end,
        };
        let next =
            if last.start() == end.start() { source_code.token_after(span.end) } else { Some(end) };
        let Some(next) = next else { return };

        if matches!(
            checker.ctx.nodes().parent_kind(node.id()),
            AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                // ESTree calls these three `ExportNamedDeclaration`, or a kind of export
                | AstKind::ExportDeclaration(_)
        ) {
            return;
        }
        if is_declaration_keyword(next, checker) {
            return;
        }
        // The last statement of a block or file
        if source_code.token_after(span.end).is_none_or(|token| token.kind() == Kind::RCurly) {
            return;
        }

        let next_line = source_code.line_of(last.end()) + 1;
        let is_apart = source_code.line_of(next.start()) > next_line;
        let has_comment = checker.comment_end_lines.contains_key(&next_line);

        if self.0 == Mode::Never && is_apart && !has_comment {
            let range = Span::new(last.end(), next.start());
            let text = source_code.text_of(range);
            checker.ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Unexpected blank line after variable declarations.")
                    .with_label(span),
                |fixer| fixer.replace(range, join_but_last_line(text)),
            );
        }

        if self.0 == Mode::Always {
            let comments_end = last_comment_line(&checker.comment_end_lines, next_line);
            let has_blank_line =
                comments_end.is_none_or(|end| source_code.line_of(next.start()) > end + 1);
            if !is_apart || (has_comment && !has_blank_line) {
                let line_before_next =
                    if is_apart { comments_end } else { Some(source_code.line_of(last.end())) };
                let next_start_line = source_code.line_of(next.start());
                let (offset, text) = if line_before_next == Some(next_start_line) {
                    (next.start(), "\n\n")
                } else {
                    (source_code.line_starts()[next_start_line], "\n")
                };
                checker.ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected blank line after variable declarations.")
                        .with_label(span),
                    |fixer| fixer.replace(Span::empty(offset), text),
                );
            }
        }
    }
}

/// Whether the token at the start of a statement is the keyword `var`, `let` or `const`.
fn is_declaration_keyword(token: &Token, checker: &Checker) -> bool {
    match token.kind() {
        Kind::Var | Kind::Const => true,
        Kind::Let => {
            // A script can use `let` as a name, as in `let = 1`
            let is_name = !checker
                .source_code
                .token_after(token.end())
                .is_some_and(|next| next.kind().is_after_let());
            let is_type_keyword = if is_name { is_keyword_as_name } else { is_keyword };
            let is_typescript = checker.ctx.source_type().is_typescript();
            is_type_keyword(Kind::Let, is_typescript, checker.ecma_version)
        }
        _ => false,
    }
}

/// Last line of the comments that follow each other without a gap from `start` on.
fn last_comment_line(comment_end_lines: &FxHashMap<usize, usize>, start: usize) -> Option<usize> {
    let mut end = *comment_end_lines.get(&start)?;
    while let Some(next) = comment_end_lines.get(&(end + 1)) {
        end = *next;
    }
    Some(end)
}

/// Keeps only the last line break of the text, and puts it before the last line.
fn join_but_last_line(text: &str) -> String {
    let mut lines = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find(['\n', '\r', '\u{2028}', '\u{2029}']) {
        let length = if rest[start..].starts_with("\r\n") {
            2
        } else {
            rest[start..].chars().next().map_or(1, char::len_utf8)
        };
        lines.push(&rest[..start]);
        rest = &rest[start + length..];
    }
    format!("{}\n{rest}", lines.concat())
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NewlineAfterVar>();
}
