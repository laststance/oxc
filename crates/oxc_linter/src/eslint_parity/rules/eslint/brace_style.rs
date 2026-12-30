use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, source_code::is_whitespace},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct BraceStyle(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Style, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Style {
    /// The opening brace ends the line of its statement, `else` follows the closing brace.
    #[default]
    #[serde(rename = "1tbs")]
    OneTrueBrace,
    /// Like `1tbs`, but `else`, `catch` and `finally` start their own line.
    Stroustrup,
    /// Every brace goes on its own line.
    Allman,
}

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    /// Allow a block whose braces are on the same line.
    allow_single_line: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces where braces go around blocks.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed brace placement makes the start and end of blocks harder to find.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (foo)
    /// {
    ///   bar();
    /// }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (foo) {
    ///   bar();
    /// }
    /// ```
    BraceStyle,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent brace style for blocks.",
);

impl Rule for BraceStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::BlockStatement(block) => {
                // A block in a list of statements is free to stand anywhere
                if !matches!(
                    ctx.nodes().parent_kind(node.id()),
                    AstKind::Program(_)
                        | AstKind::BlockStatement(_)
                        | AstKind::FunctionBody(_)
                        | AstKind::StaticBlock(_)
                        | AstKind::SwitchCase(_)
                ) {
                    self.check_braces(block.span, 0, ctx);
                }
            }
            AstKind::FunctionBody(body) => self.check_braces(body.span, 0, ctx),
            // Skips the `static` keyword
            AstKind::StaticBlock(block) => self.check_braces(block.span, 1, ctx),
            AstKind::ClassBody(body) => self.check_braces(body.span, 0, ctx),
            AstKind::SwitchStatement(switch) => {
                let source_code = ctx.source_code();
                let Some(close) = source_code.last_token(switch.span) else { return };
                let first =
                    switch.cases.first().map_or_else(|| close.start(), |case| case.span.start);
                if let Some(open) = source_code.token_before(first) {
                    self.check_pair(open, close, &source_code, ctx);
                }
            }
            AstKind::IfStatement(statement) => {
                if let Statement::BlockStatement(block) = &statement.consequent
                    && statement.alternate.is_some()
                {
                    self.check_before_keyword(block.span, ctx);
                }
            }
            AstKind::TryStatement(statement) => {
                self.check_before_keyword(statement.block.span, ctx);
                if let Some(handler) = &statement.handler
                    && statement.finalizer.is_some()
                {
                    self.check_before_keyword(handler.body.span(), ctx);
                }
            }
            _ => {}
        }
    }
}

impl BraceStyle {
    /// Checks the braces of a node that ends with `}`.
    ///
    /// @param open_index - Position of the `{` among the tokens of the node.
    fn check_braces(&self, span: Span, open_index: usize, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let tokens = source_code.tokens_in(span);
        if let (Some(open), Some(close)) = (tokens.get(open_index), tokens.last()) {
            self.check_pair(open, close, &source_code, ctx);
        }
    }

    /// Reports the line breaks around one pair of braces, `validateCurlyPair` in the original.
    fn check_pair(
        &self,
        open: &Token,
        close: &Token,
        source_code: &SourceCode<'_>,
        ctx: &LintContext<'_>,
    ) {
        let Config(style, options) = *self.0;
        let (Some(before_open), Some(after_open), Some(before_close)) = (
            source_code.token_before(open.start()),
            source_code.token_after(open.end()),
            source_code.token_before(close.start()),
        ) else {
            return;
        };
        let single_line =
            options.allow_single_line && source_code.is_same_line(open.end(), close.start());
        let opens_on_statement_line = source_code.is_same_line(before_open.end(), open.start());

        if style != Style::Allman && !opens_on_statement_line {
            join_lines(
                "Opening curly brace does not appear on the same line as controlling statement.",
                open.span(),
                Span::new(before_open.end(), open.start()),
                source_code,
                ctx,
            );
        }
        if style == Style::Allman && opens_on_statement_line && !single_line {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(
                    "Opening curly brace appears on the same line as controlling statement.",
                )
                .with_label(open.span()),
                |fixer| fixer.insert_text_before_range(open.span(), "\n"),
            );
        }
        if source_code.is_same_line(open.end(), after_open.start())
            && after_open.start() != close.start()
            && !single_line
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Statement inside of curly braces should be on next line.")
                    .with_label(open.span()),
                |fixer| fixer.insert_text_after_range(open.span(), "\n"),
            );
        }
        if before_close.start() != open.start()
            && !single_line
            && source_code.is_same_line(before_close.end(), close.start())
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(
                    "Closing curly brace should be on the same line as opening curly brace or on the line after the previous block.",
                )
                .with_label(close.span()),
                |fixer| fixer.insert_text_before_range(close.span(), "\n"),
            );
        }
    }

    /// Reports the `}` before `else`, `catch` or `finally`.
    fn check_before_keyword(&self, block: Span, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let Some(curly) = source_code.last_token(block) else { return };
        let Some(keyword) = source_code.token_after(curly.end()) else { return };
        let same_line = source_code.is_same_line(curly.end(), keyword.start());

        if self.0.0 == Style::OneTrueBrace && !same_line {
            join_lines(
                "Closing curly brace does not appear on the same line as the subsequent block.",
                curly.span(),
                Span::new(curly.end(), keyword.start()),
                &source_code,
                ctx,
            );
        }
        if self.0.0 != Style::OneTrueBrace && same_line {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(
                    "Closing curly brace appears on the same line as the subsequent block.",
                )
                .with_label(curly.span()),
                |fixer| fixer.insert_text_after_range(curly.span(), "\n"),
            );
        }
    }
}

/// Reports an unwanted line break. The fix gives up if a comment sits in it.
fn join_lines(
    message: &'static str,
    label: Span,
    gap: Span,
    source_code: &SourceCode<'_>,
    ctx: &LintContext<'_>,
) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(label);
    if source_code.text_of(gap).chars().all(is_whitespace) {
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(gap, " "));
    } else {
        ctx.diagnostic(diagnostic);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<BraceStyle>();
}
