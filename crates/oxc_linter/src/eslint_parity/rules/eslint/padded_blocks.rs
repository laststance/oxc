use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::SourceCode,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PaddedBlocks(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Kinds, Options);

/// One setting for everything, or one per kind. A kind that is left out is not checked.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Kinds {
    All(Padding),
    Each { blocks: Option<Padding>, switches: Option<Padding>, classes: Option<Padding> },
}

impl Default for Kinds {
    fn default() -> Self {
        Self::All(Padding::Always)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Padding {
    /// Require blank lines at the start and end.
    Always,
    /// Disallow blank lines at the start and end.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
struct Options {
    /// Skip blocks that start and end on one line.
    allow_single_line_blocks: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows blank lines at the start and end of blocks.
    ///
    /// ### Why is this bad?
    ///
    /// Blocks padded in different ways make code look uneven.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (ready) {
    ///   start();
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// if (ready) {
    ///
    ///   start();
    ///
    /// }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    PaddedBlocks,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow padding within blocks.",
);

impl Rule for PaddedBlocks {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (blocks, switches, classes) = match &self.0.0 {
            Kinds::All(padding) => (Some(*padding), Some(*padding), Some(*padding)),
            Kinds::Each { blocks, switches, classes } => (*blocks, *switches, *classes),
        };
        // Where to look for the opening brace
        let (padding, is_empty) = match node.kind() {
            AstKind::SwitchStatement(statement) => (switches, statement.cases.is_empty()),
            AstKind::BlockStatement(block) => (blocks, block.body.is_empty()),
            // ESTree calls a function body `BlockStatement` too
            AstKind::FunctionBody(body) => {
                (blocks, body.statements.is_empty() && body.directives.is_empty())
            }
            AstKind::StaticBlock(block) => (blocks, block.body.is_empty()),
            AstKind::ClassBody(body) => (classes, body.body.is_empty()),
            _ => return,
        };
        let Some(padding) = padding else { return };
        if is_empty {
            return;
        }
        let source_code = ctx.source_code();
        let span = node.kind().span();
        let open = match node.kind() {
            AstKind::SwitchStatement(statement) => {
                statement.cases.first().and_then(|case| source_code.token_before(case.span.start))
            }
            // Skips `static`
            AstKind::StaticBlock(_) => source_code.tokens_in(span).get(1),
            _ => source_code.first_token(span),
        };
        let (Some(open), Some(close)) = (open, source_code.last_token(span)) else { return };
        self.check(padding, &source_code, open, close, ctx);
    }
}

impl PaddedBlocks {
    fn check(
        &self,
        padding: Padding,
        source_code: &SourceCode,
        open: &Token,
        close: &Token,
        ctx: &LintContext,
    ) {
        let (Some(first), Some(last)) =
            (first_in_block(source_code, open.span()), last_in_block(source_code, close.span()))
        else {
            return;
        };
        let (Some(before_first), Some(after_last)) = (
            source_code.token_or_comment_before(first.start),
            source_code.token_or_comment_after(last.end),
        ) else {
            return;
        };
        if self.0.1.allow_single_line_blocks
            && source_code.is_same_line(before_first.end, after_last.start)
        {
            return;
        }
        let is_padded =
            |end: u32, start: u32| source_code.line_of(start) >= source_code.line_of(end) + 2;
        let has_top = is_padded(before_first.end, first.start);
        let has_bottom = is_padded(last.end, after_last.start);
        let top = Span::new(before_first.start, first.start);
        let bottom = Span::new(last.end, after_last.start);

        match padding {
            Padding::Always => {
                let message = "Block must be padded by blank lines.";
                if !has_top {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(message).with_label(top),
                        |fixer| fixer.replace(Span::empty(before_first.end), "\n"),
                    );
                }
                if !has_bottom {
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(message).with_label(bottom),
                        |fixer| fixer.replace(Span::empty(after_last.start), "\n"),
                    );
                }
            }
            Padding::Never => {
                let message = "Block must not be padded by blank lines.";
                // The indentation of the line that follows stays
                let line_start =
                    |offset: u32| source_code.line_starts()[source_code.line_of(offset)];
                if has_top {
                    let range = Span::new(before_first.end, line_start(first.start));
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(message).with_label(top),
                        |fixer| fixer.replace(range, "\n"),
                    );
                }
                if has_bottom {
                    let range = Span::new(last.end, line_start(after_last.start));
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn(message).with_label(bottom),
                        |fixer| fixer.replace(range, "\n"),
                    );
                }
            }
        }
    }
}

fn is_comment(source_code: &SourceCode, span: Span) -> bool {
    let text = source_code.text_of(span);
    text.starts_with("//") || text.starts_with("/*")
}

/// The first thing after `{` that is not a comment on the same line.
fn first_in_block(source_code: &SourceCode, open: Span) -> Option<Span> {
    let mut previous = open;
    loop {
        let next = source_code.token_or_comment_after(previous.end)?;
        if !(is_comment(source_code, next) && source_code.is_same_line(previous.end, next.start)) {
            return Some(next);
        }
        previous = next;
    }
}

/// The last thing before `}` that is not a comment on the same line.
fn last_in_block(source_code: &SourceCode, close: Span) -> Option<Span> {
    let mut next = close;
    loop {
        let previous = source_code.token_or_comment_before(next.start)?;
        if !(is_comment(source_code, previous)
            && source_code.is_same_line(previous.end, next.start))
        {
            return Some(previous);
        }
        next = previous;
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PaddedBlocks>();
}
