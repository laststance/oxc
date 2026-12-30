use lazy_regex::{Lazy, Regex, lazy_regex};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::JSXExpression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{
        SourceCode,
        source_code::is_whitespace,
        utils::ecma_regex::{EcmaRegex, deserialize_pattern},
    },
    rule::{Rule, TupleRuleConfig},
};

static URL: Lazy<Regex> = lazy_regex!(r"[^:/?#]://[^?#]");

#[derive(Debug, Default, Clone)]
pub struct MaxLen(Box<Options>);

/// `[code, tabWidth, options]`. The options object may also take the first or second place.
#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<LengthOrOptions>, Option<LengthOrOptions>, Option<Options>);

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum LengthOrOptions {
    Length(u32),
    Options(Options),
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Maximum line length. Defaults to 80.
    code: Option<u32>,
    /// Maximum length of a line that holds only a comment. Defaults to `code`.
    comments: Option<u32>,
    /// Width of a tab. Defaults to 4.
    tab_width: Option<u32>,
    /// Ignores lines that match this regular expression.
    #[serde(deserialize_with = "deserialize_pattern")]
    #[schemars(with = "Option<String>")]
    ignore_pattern: Option<EcmaRegex>,
    /// Ignores all trailing comments and comments on their own line.
    ignore_comments: bool,
    /// Ignores lines that hold a string.
    ignore_strings: bool,
    /// Ignores lines that hold a URL.
    ignore_urls: bool,
    /// Ignores lines that hold a template literal.
    ignore_template_literals: bool,
    /// Ignores lines that hold a regular expression.
    ignore_reg_exp_literals: bool,
    /// Ignores comments after code on the same line.
    ignore_trailing_comments: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces a maximum line length.
    ///
    /// ### Why is this bad?
    ///
    /// Very long lines are hard to read, and they do not fit next to another file on a screen.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default `{ "code": 80 }` option:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = { "bar": "This is a bar.", "baz": { "qux": "This is a qux" }, "difficult": "to read" };
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule with the default `{ "code": 80 }` option:
    /// ```js
    /// var foo = {
    ///   bar: "This is a bar.",
    ///   baz: { qux: "This is a qux" },
    ///   difficult: "to read",
    /// };
    /// ```
    MaxLen,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum line length.",
);

impl Rule for MaxLen {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let Config(first, second, third) =
            serde_json::from_value::<TupleRuleConfig<Config>>(value)?.into_inner();
        let mut code = None;
        let mut tab_width = None;
        // Only the last entry counts as the options object
        let mut options = Options::default();
        match first {
            Some(LengthOrOptions::Length(length)) => code = Some(length),
            Some(LengthOrOptions::Options(first)) if second.is_none() => options = first,
            _ => {}
        }
        match second {
            Some(LengthOrOptions::Length(width)) => tab_width = Some(width),
            Some(LengthOrOptions::Options(second)) if third.is_none() => options = second,
            _ => {}
        }
        if let Some(third) = third {
            options = third;
        }
        options.code = code.or(options.code);
        options.tab_width = tab_width.or(options.tab_width);
        Ok(Self(Box::new(options)))
    }

    fn run_once(&self, ctx: &LintContext) {
        let options = &*self.0;
        let source_code = ctx.source_code();
        let max_length = i64::from(options.code.unwrap_or(80));
        let tab_width = i64::from(options.tab_width.unwrap_or(4));
        // Zero is falsy in the original, so it means no limit of its own
        let max_comment_length = options.comments.filter(|length| *length > 0).map(i64::from);
        let ignore_trailing_comments = options.ignore_trailing_comments || options.ignore_comments;
        let comments = if ignore_trailing_comments || max_comment_length.is_some() {
            comments_or_containers(ctx, &source_code)
        } else {
            vec![]
        };
        let mut index = 0;

        for line in 0..source_code.line_count() {
            let span = source_code.line_span(line);
            let mut text = source_code.text_of(span);
            let mut is_comment = false;

            // Move to the last comment that starts on this line or above
            while comments
                .get(index + 1)
                .is_some_and(|comment| source_code.line_of(comment.start) <= line)
            {
                index += 1;
            }
            if let Some(comment) = comments.get(index) {
                if is_full_line_comment(&source_code, line, span, *comment) {
                    is_comment = true;
                } else if ignore_trailing_comments {
                    // Several comments can trail the same line
                    for comment in comments[..=index].iter().rev() {
                        if !is_trailing_comment(&source_code, line, span.start, text, *comment) {
                            break;
                        }
                        text = text[..(comment.start - span.start) as usize]
                            .trim_end_matches(is_whitespace);
                    }
                }
            }

            let limit = max_comment_length.filter(|_| is_comment);
            let length = line_length(text, tab_width);
            if length <= limit.unwrap_or(max_length)
                || (is_comment && options.ignore_comments)
                || options.ignore_pattern.as_ref().is_some_and(|pattern| pattern.is_match(text))
                || (options.ignore_urls && URL.is_match(text))
                || holds_ignored_literal(options, &source_code, span)
            {
                continue;
            }
            let message = match limit {
                Some(limit) => {
                    format!(
                        "This line has a comment length of {length}. Maximum allowed is {limit}."
                    )
                }
                None => {
                    format!("This line has a length of {length}. Maximum allowed is {max_length}.")
                }
            };
            #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
            let end = span.start + text.len() as u32;
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(Span::new(span.start, end)));
        }
    }
}

/// Spans of all comments. A comment in `{/* */}` on one line counts with its braces.
fn comments_or_containers(ctx: &LintContext, source_code: &SourceCode) -> Vec<Span> {
    let containers: Vec<Span> = if ctx.source_type().is_jsx() {
        ctx.nodes()
            .iter()
            .filter_map(|node| match node.kind() {
                AstKind::JSXExpressionContainer(container)
                    if matches!(container.expression, JSXExpression::EmptyExpression(_))
                        && source_code.is_same_line(container.span.start, container.span.end) =>
                {
                    Some(container.span)
                }
                _ => None,
            })
            .collect()
    } else {
        vec![]
    };
    let mut spans: Vec<Span> = source_code
        .comment_spans()
        .map(|comment| {
            let index = containers.partition_point(|container| container.end <= comment.start);
            match containers.get(index) {
                Some(container) if container.start < comment.start => *container,
                _ => comment,
            }
        })
        .collect();
    spans.dedup();
    spans
}

/// Whether nothing but `comment` stands on the line, apart from whitespace before it.
fn is_full_line_comment(source_code: &SourceCode, line: usize, span: Span, comment: Span) -> bool {
    let start_line = source_code.line_of(comment.start);
    let starts_line = start_line < line
        || (start_line == line
            && source_code
                .text_of(Span::new(span.start, comment.start))
                .chars()
                .all(is_whitespace));
    starts_line && (source_code.line_of(comment.end) > line || comment.end == span.end)
}

/// Whether `comment` starts on the line and reaches the end of `text`, the rest of that line.
fn is_trailing_comment(
    source_code: &SourceCode,
    line: usize,
    line_start: u32,
    text: &str,
    comment: Span,
) -> bool {
    source_code.line_of(comment.start) == line
        && (source_code.line_of(comment.end) > line
            || (comment.end - line_start) as usize == text.len())
}

/// Counts code points, and lets each tab reach the next tab stop.
fn line_length(line: &str, tab_width: i64) -> i64 {
    let mut code_points = 0;
    // Tab stops count from UTF-16 units, unlike the length itself
    let mut units = 0;
    let mut extra = 0;
    for char in line.chars() {
        if char == '\t' {
            let since_tab_stop = if tab_width == 0 { 0 } else { (units + extra) % tab_width };
            extra += tab_width - since_tab_stop - 1;
        }
        code_points += 1;
        units += if char.len_utf16() == 2 { 2 } else { 1 };
    }
    code_points + extra
}

/// Whether a string, template or regular expression that the options ignore touches the line.
fn holds_ignored_literal(options: &Options, source_code: &SourceCode, line: Span) -> bool {
    let from = source_code.tokens().partition_point(|token| token.end() < line.start);
    source_code.tokens()[from..].iter().take_while(|token| token.start() <= line.end).any(|token| {
        match token.kind() {
            Kind::Str => options.ignore_strings,
            Kind::NoSubstitutionTemplate
            | Kind::TemplateHead
            | Kind::TemplateMiddle
            | Kind::TemplateTail => options.ignore_template_literals,
            Kind::RegExp => options.ignore_reg_exp_literals,
            _ => false,
        }
    })
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxLen>();
}
