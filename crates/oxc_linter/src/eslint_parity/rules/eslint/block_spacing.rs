use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, Comment};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_tokens::is_token_on_same_line,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct BlockSpacing(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require spaces inside the braces of a one-line block.
    #[default]
    Always,
    /// Disallow spaces inside the braces of a one-line block.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing inside the braces of blocks that open and close on the same line.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing inside braces makes one-line blocks harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function foo() {return true;}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo() { return true; }
    /// ```
    BlockSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description =
        "Disallow or enforce spaces inside of blocks after opening block and before closing block.",
);

impl Rule for BlockSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        // ESTree calls a function body a `BlockStatement` too
        if !matches!(
            node.kind(),
            AstKind::BlockStatement(_)
                | AstKind::FunctionBody(_)
                | AstKind::StaticBlock(_)
                | AstKind::SwitchStatement(_)
        ) {
            return;
        }
        let source_code = ctx.source_code();
        let span = node.kind().span();
        let tokens = source_code.tokens_in(span);
        let open = match node.kind() {
            AstKind::SwitchStatement(switch) => match switch.cases.first() {
                Some(case) => source_code.token_before(case.span.start),
                None => tokens.len().checked_sub(2).map(|index| &tokens[index]),
            },
            // Skips the `static` keyword
            AstKind::StaticBlock(_) => tokens.get(1),
            _ => tokens.first(),
        };
        // Behind a modifier that only `tsc` refuses, as in `in static {}`, it is the `static` keyword
        let open = open.filter(|open| open.kind() == Kind::LCurly);
        let (Some(open), Some(close)) = (open, tokens.last()) else { return };
        let (open, close) = (open.span(), close.span());
        let (Some(first), Some(last)) = (
            source_code.token_or_comment_after(open.end),
            source_code.token_or_comment_before(close.start),
        ) else {
            return;
        };
        let always = self.0 == Mode::Always;
        // Empty braces are fine, and `never` cannot join a line comment to the brace
        if first == close
            || (!always && source_code.comments_in(first).first().is_some_and(Comment::is_line))
        {
            return;
        }
        let is_valid = |left: Span, right: Span| {
            !is_token_on_same_line(&source_code, left, right)
                || source_code.is_space_between(left.end, right.start) == always
        };

        if !is_valid(open, first) {
            if always {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Requires a space after '{'.").with_label(open),
                    |fixer| fixer.insert_text_before_range(first, " "),
                );
            } else {
                let gap = Span::new(open.end, first.start);
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Unexpected space(s) after '{'.").with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }
        if !is_valid(last, close) {
            if always {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Requires a space before '}'.").with_label(close),
                    |fixer| fixer.insert_text_after_range(last, " "),
                );
            } else {
                let gap = Span::new(last.end, close.start);
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Unexpected space(s) before '}'.").with_label(gap),
                    |fixer| fixer.delete_range(gap),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<BlockSpacing>();
}
