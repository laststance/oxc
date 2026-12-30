use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::eslint_a::NumberOr},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MaxLines(Box<Config>);

type Config = NumberOr<Options>;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Most lines a file may hold. Defaults to 300.
    max: Option<u64>,
    /// Leaves out lines that hold only comments.
    skip_comments: bool,
    /// Leaves out empty lines and lines of spaces.
    skip_blank_lines: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the number of lines of a file.
    ///
    /// ### Why is this bad?
    ///
    /// Long files are hard to find things in, and often hold several concerns.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// const a = 1;
    /// const b = 2;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// const a = 1;
    /// ```
    MaxLines,
    eslint,
    pedantic,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of lines per file.",
);

/// Zero-based lines that hold a comment and no code.
fn comment_lines(ctx: &LintContext) -> FxHashSet<usize> {
    let source_code = ctx.source_code();
    let mut lines = FxHashSet::default();
    // A `#!` line is a comment too, and the lines of the others are the same
    for comment in source_code.comment_spans() {
        let mut start = source_code.line_of(comment.start);
        let mut end = source_code.line_of(comment.end) + 1;
        // A line that code shares with the comment is not a comment line
        if source_code
            .token_before(comment.start)
            .is_some_and(|token| source_code.is_same_line(token.end(), comment.start))
        {
            start += 1;
        }
        if source_code
            .token_after(comment.end)
            .is_some_and(|token| source_code.is_same_line(comment.end, token.start()))
        {
            end -= 1;
        }
        lines.extend(start..end);
    }
    lines
}

impl Rule for MaxLines {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let (max, skip_comments, skip_blank_lines) = match &*self.0 {
            Config::Number(max) => (*max, false, false),
            Config::Object(options) => {
                (options.max.unwrap_or(300), options.skip_comments, options.skip_blank_lines)
            }
        };
        let source_code = ctx.source_code();
        let comments = if skip_comments { comment_lines(ctx) } else { FxHashSet::default() };
        let last = source_code.line_count() - 1;
        // A break at the end of the file does not start one more line
        let ends_with_empty_line =
            last > 0 && source_code.lines().nth(last).is_some_and(|(_, text)| text.is_empty());
        let mut count = 0;
        let mut first_too_many = None;
        for (line, (start, text)) in source_code.lines().enumerate() {
            if (ends_with_empty_line && line == last)
                || (skip_blank_lines && text.trim_matches(is_whitespace).is_empty())
                || comments.contains(&line)
            {
                continue;
            }
            if count == max {
                first_too_many = Some(start);
            }
            count += 1;
        }
        let Some(start) = first_too_many else { return };
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let end = source_code.text().len() as u32;
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "File has too many lines ({count}). Maximum allowed is {max}."
            ))
            .with_label(Span::new(start, end)),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxLines>();
}
