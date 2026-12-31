use std::sync::LazyLock;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::Comment;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::{comments::is_tool_comment, ecma_regex::EcmaRegex},
    },
    rule::{Rule, TupleRuleConfig},
};

/// Compiles one of the fixed patterns of the original.
fn regex(pattern: &str) -> EcmaRegex {
    EcmaRegex::new(pattern, "u").expect("a fixed pattern of this rule")
}

static LETTER: LazyLock<EcmaRegex> = LazyLock::new(|| regex(r"\p{L}"));
static URL: LazyLock<EcmaRegex> = LazyLock::new(|| regex(r"^\s*[^:/?#\s]+:\/\/[^?#]"));

#[derive(Debug, Default, Clone)]
pub struct CapitalizedComments(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<Mode>, Option<Options>);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Comments start with a capital letter.
    #[default]
    Always,
    /// Comments start with a small letter.
    Never,
}

/// Settings for all comments, or one object for each kind.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    line: Option<Settings>,
    block: Option<Settings>,
    /// Skips comments that start with this regular expression.
    ignore_pattern: Option<String>,
    /// Skips comments with code on both sides.
    ignore_inline_comments: Option<bool>,
    /// Skips a comment that follows a comment.
    ignore_consecutive_comments: Option<bool>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(clippy::struct_field_names, reason = "the options of the original")]
struct Settings {
    /// Skips comments that start with this regular expression.
    ignore_pattern: Option<String>,
    /// Skips comments with code on both sides.
    ignore_inline_comments: bool,
    /// Skips a comment that follows a comment.
    ignore_consecutive_comments: bool,
}

/// [`Settings`] with the pattern compiled.
#[expect(clippy::struct_field_names, reason = "the options of the original")]
struct Checked {
    ignore_pattern: Option<EcmaRegex>,
    ignore_inline_comments: bool,
    ignore_consecutive_comments: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a capital first letter in comments.
    ///
    /// ### Why is this bad?
    ///
    /// Comments in one style read like one author wrote them.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `"always"` option:
    /// ```js
    /// // lowercase comment
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // Capitalized comment
    /// ```
    CapitalizedComments,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce or disallow capitalization of the first letter of a comment.",
);

impl Options {
    /// The settings of one kind of comment. Without an object for the kind, the whole object
    /// counts.
    fn checked(&self, own: Option<&Settings>) -> Checked {
        let (pattern, inline, consecutive) = match own {
            Some(own) => (
                own.ignore_pattern.as_deref(),
                own.ignore_inline_comments,
                own.ignore_consecutive_comments,
            ),
            None => (
                self.ignore_pattern.as_deref(),
                self.ignore_inline_comments.unwrap_or_default(),
                self.ignore_consecutive_comments.unwrap_or_default(),
            ),
        };
        Checked {
            ignore_pattern: pattern
                .filter(|pattern| !pattern.is_empty())
                .and_then(|pattern| EcmaRegex::new(&format!(r"^\s*(?:{pattern})"), "u").ok()),
            ignore_inline_comments: inline,
            ignore_consecutive_comments: consecutive,
        }
    }
}

/// Matches `\p{L}`.
fn is_letter(char: char) -> bool {
    if char.is_ascii() {
        return char.is_ascii_alphabetic();
    }
    LETTER.is_match(char.encode_utf8(&mut [0; 4]))
}

/// Whether code, or another comment, sits on the same line before and after.
fn is_inline(comment: &Comment, source_code: &SourceCode) -> bool {
    let before = source_code.token_or_comment_before(comment.span.start);
    let after = source_code.token_or_comment_after(comment.span.end);
    before.is_some_and(|before| source_code.is_same_line(before.end, comment.span.start))
        && after.is_some_and(|after| source_code.is_same_line(comment.span.end, after.start))
}

/// Whether no code lies between this comment and the one before it.
fn follows_comment(comment: &Comment, source_code: &SourceCode) -> bool {
    let comments = source_code.comments();
    let index = comments.partition_point(|other| other.span.start < comment.span.start);
    index.checked_sub(1).is_some_and(|previous| {
        let end = comments[previous].span.end;
        source_code.token_before(comment.span.start).is_none_or(|token| token.end() <= end)
    })
}

/// Whether the first letter of the comment has the wanted case, or an option skips it.
fn is_valid(
    comment: &Comment,
    settings: &Checked,
    mode: Mode,
    ctx: &LintContext,
    source_code: &SourceCode,
) -> bool {
    let value = ctx.source_range(comment.content_span());
    if is_tool_comment(value) {
        return true;
    }
    let without_asterisks = value.cow_replace('*', "");
    if settings.ignore_pattern.as_ref().is_some_and(|it| it.is_match(&without_asterisks))
        || (settings.ignore_inline_comments && is_inline(comment, source_code))
        || (settings.ignore_consecutive_comments && follows_comment(comment, source_code))
        || (without_asterisks.contains("://") && URL.is_match(&without_asterisks))
    {
        return true;
    }
    let Some(first) = without_asterisks.chars().find(|char| !is_whitespace(*char)) else {
        return true;
    };
    if !is_letter(first) {
        return true;
    }
    match mode {
        Mode::Always => first.to_uppercase().eq([first]),
        Mode::Never => first.to_lowercase().eq([first]),
    }
}

impl Rule for CapitalizedComments {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let source_code = ctx.source_code();
        if source_code.comments().is_empty() {
            return;
        }
        let Config(mode, options) = &*self.0;
        let mode = mode.unwrap_or_default();
        let default_options = Options::default();
        let options = options.as_ref().unwrap_or(&default_options);
        let line = options.checked(options.line.as_ref());
        let block = options.checked(options.block.as_ref());
        for comment in source_code.comments() {
            let settings = if comment.is_line() { &line } else { &block };
            if is_valid(comment, settings, mode, ctx, &source_code) {
                continue;
            }
            let (message, is_upper) = match mode {
                Mode::Always => ("Comments should not begin with a lowercase character.", true),
                Mode::Never => ("Comments should not begin with an uppercase character.", false),
            };
            let diagnostic = OxcDiagnostic::warn(message).with_label(comment.span);
            ctx.diagnostic_with_fix(diagnostic, |fixer| {
                let content = comment.content_span();
                let value = ctx.source_range(content);
                // The first letter, which can come after other signs
                let found = value.char_indices().find(|(_, char)| is_letter(*char));
                let Some((index, char)) = found else { return fixer.noop() };
                let replacement: String = if is_upper {
                    char.to_uppercase().collect()
                } else {
                    char.to_lowercase().collect()
                };
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                let start = content.start + index as u32;
                #[expect(clippy::cast_possible_truncation, reason = "one character")]
                let end = start + char.len_utf8() as u32;
                fixer.replace(Span::new(start, end), replacement)
            });
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<CapitalizedComments>();
}
