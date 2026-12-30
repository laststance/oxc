use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_blocks::is_template},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoTrailingSpaces(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Allow lines that hold nothing but spaces.
    skip_blank_lines: bool,
    /// Allow trailing spaces on lines with a comment.
    ignore_comments: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows spaces and tabs at the end of lines.
    ///
    /// ### Why is this bad?
    ///
    /// They are invisible, and they add noise to diffs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = 0;  
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = 0;
    /// ```
    NoTrailingSpaces,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow trailing whitespace at the end of lines.",
);

/// The characters that the original calls blank, which is less than `\s`.
fn is_blank(char: char) -> bool {
    matches!(char, ' ' | '\t' | '\u{a0}' | '\u{2000}'..='\u{200b}' | '\u{3000}')
}

impl Rule for NoTrailingSpaces {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let comment_lines =
            if self.0.ignore_comments { comment_lines(&source_code) } else { FxHashSet::default() };
        let tokens = source_code.tokens();

        for (line, (start, text)) in source_code.lines().enumerate() {
            let kept = text.trim_end_matches(is_blank);
            if kept.len() == text.len() {
                continue;
            }
            #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
            let span = Span::new(start + kept.len() as u32, start + text.len() as u32);
            // Spaces inside a template literal are part of its value
            let token = tokens.get(tokens.partition_point(|token| token.end() <= span.start));
            if token.is_some_and(|token| {
                token.start() <= span.start && is_template(token.kind())
            }) || (self.0.skip_blank_lines && kept.is_empty())
                || comment_lines.contains(&line)
            {
                continue;
            }
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Trailing spaces not allowed.").with_label(span),
                |fixer| fixer.delete_range(span),
            );
        }
    }
}

/// Zero-based lines that the original counts as comment lines.
fn comment_lines(source_code: &SourceCode<'_>) -> FxHashSet<usize> {
    let mut lines = FxHashSet::default();
    // ESLint lists a hashbang among the comments
    if source_code.text().trim_start_matches('\u{feff}').starts_with("#!") {
        lines.insert(0);
    }
    for comment in source_code.comments() {
        let first = source_code.line_of(comment.span.start);
        let last = source_code.line_of(comment.span.end);
        // The line that closes a block comment can hold code
        let end = if comment.is_line() { last + 1 } else { last };
        lines.extend(first..end);
    }
    lines
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTrailingSpaces>();
}
