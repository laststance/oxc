use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_spacing::token_or_comment_value},
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SpaceInParens(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space inside parentheses.
    Always,
    /// Disallow spaces inside parentheses.
    #[default]
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Options {
    /// Neighbors that reverse the setting.
    exceptions: Vec<Exception>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
enum Exception {
    #[serde(rename = "{}")]
    Braces,
    #[serde(rename = "[]")]
    Brackets,
    #[serde(rename = "()")]
    Parens,
    /// `()` with nothing inside.
    #[serde(rename = "empty")]
    Empty,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows spaces inside parentheses.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing inside parentheses makes code look uneven.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// foo( 'bar' );
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo('bar');
    /// ```
    SpaceInParens,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing inside parentheses.",
);

impl Rule for SpaceInParens {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        for token in source_code.tokens() {
            match token.kind() {
                Kind::LParen => self.check_opening(&source_code, token, ctx),
                Kind::RParen => self.check_closing(&source_code, token, ctx),
                _ => {}
            }
        }
    }
}

impl SpaceInParens {
    fn has_exception(&self, exception: Exception) -> bool {
        self.0.1.exceptions.contains(&exception)
    }

    fn check_opening(&self, source_code: &SourceCode, paren: &Token, ctx: &LintContext) {
        let Some(next) = source_code.token_or_comment_after(paren.end()) else { return };
        let value = token_or_comment_value(source_code, next);
        // For `()`, `empty` lists `)` among the openers
        let is_exception = (self.has_exception(Exception::Braces) && value == "{")
            || (self.has_exception(Exception::Brackets) && value == "[")
            || (self.has_exception(Exception::Parens) && value == "(")
            || (self.has_exception(Exception::Empty) && value == ")");
        let always = self.0.0 == Mode::Always;
        let gap = Span::new(paren.end(), next.start);
        let has_space = source_code.is_space_between(gap.start, gap.end);

        if !has_space {
            let is_empty = is_punctuator_text(source_code, next, ")");
            if (self.has_exception(Exception::Empty) || !is_empty) && always != is_exception {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("There must be a space after this paren.")
                        .with_label(paren.span()),
                    |fixer| fixer.replace(Span::empty(paren.end()), " "),
                );
            }
        } else if source_code.is_same_line(paren.end(), next.start)
            && !source_code.text_of(next).starts_with("//")
            && always == is_exception
        {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("There should be no space after this paren.").with_label(gap),
                |fixer| fixer.delete_range(gap),
            );
        }
    }

    fn check_closing(&self, source_code: &SourceCode, paren: &Token, ctx: &LintContext) {
        let Some(previous) = source_code.token_or_comment_before(paren.start()) else { return };
        let value = token_or_comment_value(source_code, previous);
        let is_exception = (self.has_exception(Exception::Braces) && value == "}")
            || (self.has_exception(Exception::Brackets) && value == "]")
            || (self.has_exception(Exception::Parens) && value == ")")
            || (self.has_exception(Exception::Empty) && value == "(");
        let always = self.0.0 == Mode::Always;
        let gap = Span::new(previous.end, paren.start());
        let has_space = source_code.is_space_between(gap.start, gap.end);

        if !has_space {
            let is_empty = is_punctuator_text(source_code, previous, "(");
            if (self.has_exception(Exception::Empty) || !is_empty) && always != is_exception {
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("There must be a space before this paren.")
                        .with_label(paren.span()),
                    |fixer| fixer.replace(Span::empty(paren.start()), " "),
                );
            }
        } else if source_code.is_same_line(previous.end, paren.start()) && always == is_exception {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("There should be no space before this paren.").with_label(gap),
                |fixer| fixer.delete_range(gap),
            );
        }
    }
}

/// Whether the neighbor is this punctuator, and not a comment with that text.
fn is_punctuator_text(source_code: &SourceCode, neighbor: Span, punctuator: &str) -> bool {
    source_code.text_of(neighbor) == punctuator
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SpaceInParens>();
}
