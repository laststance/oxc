use std::borrow::Cow;

use cow_utils::CowUtils;
use schemars::JsonSchema;
use serde::Deserialize;
use unicode_segmentation::UnicodeSegmentation;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};
use oxc_syntax::number::ToJsString;

use crate::{
    context::LintContext,
    eslint_parity::{
        source_code::{is_line_break, is_whitespace},
        utils::ecma_regex::EcmaRegex,
    },
    fixer::RuleFixer,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct BanTsComment(Box<Settings>);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum AllowWithDescription {
    #[default]
    AllowWithDescription,
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Format {
    /// Regular expression that a description has to match.
    description_format: Option<String>,
}

/// Whether to ban a directive, or to ask for a description.
#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(untagged)]
enum DirectiveOption {
    Ban(bool),
    WithDescription(AllowWithDescription),
    Format(Format),
}

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    #[serde(rename = "minimumDescriptionLength")]
    minimum_description_length: f64,
    #[serde(rename = "ts-check")]
    ts_check: DirectiveOption,
    #[serde(rename = "ts-expect-error")]
    ts_expect_error: DirectiveOption,
    #[serde(rename = "ts-ignore")]
    ts_ignore: DirectiveOption,
    #[serde(rename = "ts-nocheck")]
    ts_nocheck: DirectiveOption,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            minimum_description_length: 3.0,
            ts_check: DirectiveOption::Ban(false),
            ts_expect_error: DirectiveOption::WithDescription(
                AllowWithDescription::AllowWithDescription,
            ),
            ts_ignore: DirectiveOption::Ban(true),
            ts_nocheck: DirectiveOption::Ban(true),
        }
    }
}

/// What one directive asks of a comment.
#[derive(Debug, Clone)]
enum Demand {
    Nothing,
    Absence,
    /// A description, which may also have to match a pattern. The text is the pattern's `source`.
    Description(Option<(EcmaRegex, String)>),
}

#[derive(Debug, Clone)]
struct Settings {
    minimum_description_length: f64,
    check: Demand,
    expect_error: Demand,
    ignore: Demand,
    nocheck: Demand,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            minimum_description_length: 3.0,
            check: Demand::Nothing,
            expect_error: Demand::Description(None),
            ignore: Demand::Absence,
            nocheck: Demand::Absence,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Directive {
    Check,
    Nocheck,
    ExpectError,
    Ignore,
}

impl Directive {
    fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Nocheck => "nocheck",
            Self::ExpectError => "expect-error",
            Self::Ignore => "ignore",
        }
    }
}

/// The `source` that JavaScript gives a regular expression, which escapes `/` and line breaks.
fn regexp_source(pattern: &str) -> String {
    let mut source = String::with_capacity(pattern.len());
    let mut is_escaped = false;
    let mut is_in_class = false;
    for char in pattern.chars() {
        let line_break = match char {
            '\n' => Some("n"),
            '\r' => Some("r"),
            '\u{2028}' => Some("u2028"),
            '\u{2029}' => Some("u2029"),
            _ => None,
        };
        if let Some(name) = line_break {
            if !is_escaped {
                source.push('\\');
            }
            source.push_str(name);
            is_escaped = false;
            continue;
        }
        if char == '/' && !is_escaped && !is_in_class {
            source.push('\\');
        }
        source.push(char);
        if !is_escaped {
            is_in_class = match char {
                '[' => true,
                ']' => false,
                _ => is_in_class,
            };
        }
        is_escaped = !is_escaped && char == '\\';
    }
    source
}

/// Reads `@ts-<name>` at the start of a text, and what follows it.
fn read_directive(text: &str, directives: [Directive; 2]) -> Option<(Directive, &str)> {
    let text = text.trim_start_matches(is_whitespace).strip_prefix("@ts-")?;
    directives
        .into_iter()
        .find_map(|directive| Some((directive, text.strip_prefix(directive.name())?)))
}

/// Directive of a comment and its description, if the comment is one TypeScript reads.
fn find_directive(value: &str, is_line: bool) -> Option<(Directive, &str)> {
    let suppressions = [Directive::ExpectError, Directive::Ignore];
    if is_line {
        // A pragma may have a third slash
        let pragma = value.strip_prefix('/').unwrap_or(value);
        return read_directive(pragma, [Directive::Check, Directive::Nocheck])
            .or_else(|| read_directive(value.trim_start_matches('/'), suppressions));
    }
    // In a block comment only the last line counts
    let last = value.rsplit(is_line_break).next().unwrap_or(value);
    let last = last.trim_start_matches(is_whitespace).trim_start_matches(['/', '*']);
    read_directive(last, suppressions)
}

/// Length of a description the way the original counts it, in graphemes beyond ASCII.
fn string_length(text: &str) -> usize {
    if text.bytes().all(|byte| (0x20..=0x7f).contains(&byte)) {
        text.len()
    } else {
        text.graphemes(true).count()
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `@ts-` comments that change what the compiler reports, or asks them to say why.
    ///
    /// ### Why is this bad?
    ///
    /// Such a comment hides errors, and without a reason nobody knows when it can go.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// // @ts-ignore
    /// const a: number = "a";
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// // @ts-expect-error: the types of this package are wrong
    /// const a: number = "a";
    /// ```
    BanTsComment,
    typescript,
    pedantic,
    suggestion,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow `@ts-` comments or require descriptions after directives.",
);

impl Rule for BanTsComment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<DefaultRuleConfig<Config>>(value)?.into_inner();
        let demand = |option: DirectiveOption| match option {
            DirectiveOption::Ban(true) => Ok(Demand::Absence),
            DirectiveOption::Ban(false) => Ok(Demand::Nothing),
            DirectiveOption::WithDescription(_) => Ok(Demand::Description(None)),
            DirectiveOption::Format(Format { description_format }) => {
                // An object without a pattern asks for nothing
                let Some(pattern) = description_format.filter(|pattern| !pattern.is_empty()) else {
                    return Ok(Demand::Nothing);
                };
                let regex = EcmaRegex::new(&pattern, "").map_err(serde::de::Error::custom)?;
                Ok::<_, serde_json::Error>(Demand::Description(Some((
                    regex,
                    regexp_source(&pattern),
                ))))
            }
        };
        Ok(Self(Box::new(Settings {
            minimum_description_length: config.minimum_description_length,
            check: demand(config.ts_check)?,
            expect_error: demand(config.ts_expect_error)?,
            ignore: demand(config.ts_ignore)?,
            nocheck: demand(config.ts_nocheck)?,
        })))
    }

    fn run_once(&self, ctx: &LintContext) {
        let text = ctx.source_text();
        let program = ctx.nodes().program();
        let first_statement = program
            .directives
            .first()
            .map(GetSpan::span)
            .or_else(|| program.body.first().map(GetSpan::span));
        // ESLint counts the `#!` line as a comment
        if let Some(hashbang) = &program.hashbang {
            self.check(hashbang.value.as_str(), hashbang.span, false, first_statement, ctx);
        }
        for comment in ctx.semantic().comments() {
            let value = comment.content_span().source_text(text);
            self.check(value, comment.span, comment.is_line(), first_statement, ctx);
        }
    }
}

impl BanTsComment {
    fn check(
        &self,
        value: &str,
        span: Span,
        is_line: bool,
        first_statement: Option<Span>,
        ctx: &LintContext,
    ) {
        let Some((directive, description)) = find_directive(value, is_line) else { return };
        // `@ts-nocheck` only works above the first statement
        if directive == Directive::Nocheck
            && let Some(first) = first_statement
            && (first.start < span.start
                || !ctx.source_range(Span::new(span.start, first.start)).contains(is_line_break))
        {
            return;
        }
        let settings = &self.0;
        let demand = match directive {
            Directive::Check => &settings.check,
            Directive::Nocheck => &settings.nocheck,
            Directive::ExpectError => &settings.expect_error,
            Directive::Ignore => &settings.ignore,
        };
        let name = directive.name();
        let message: Cow<str> = match demand {
            Demand::Nothing => return,
            Demand::Absence if directive == Directive::Ignore => {
                let diagnostic = OxcDiagnostic::warn(
                    "Use \"@ts-expect-error\" instead of \"@ts-ignore\", as \"@ts-ignore\" will \
                     do nothing if the following line is error-free.",
                )
                .with_label(span);
                ctx.diagnostic_with_suggestion(diagnostic, |fixer: RuleFixer| {
                    let value = value.cow_replacen("@ts-ignore", "@ts-expect-error", 1);
                    let comment =
                        if is_line { format!("//{value}") } else { format!("/*{value}*/") };
                    fixer
                        .replace(span, comment)
                        .with_message("Replace \"@ts-ignore\" with \"@ts-expect-error\".")
                });
                return;
            }
            Demand::Absence => {
                format!("Do not use \"@ts-{name}\" because it alters compilation errors.").into()
            }
            Demand::Description(format) => {
                let length = string_length(description.trim_matches(is_whitespace));
                let minimum = settings.minimum_description_length;
                #[expect(clippy::cast_precision_loss, reason = "comments are short")]
                if (length as f64) < minimum {
                    format!(
                        "Include a description after the \"@ts-{name}\" directive to explain why \
                         the @ts-{name} is necessary. The description must be {} characters or \
                         longer.",
                        minimum.to_js_string()
                    )
                    .into()
                } else {
                    match format {
                        Some((regex, source)) if !regex.is_match(description) => format!(
                            "The description for the \"@ts-{name}\" directive must match the \
                             {source} format."
                        )
                        .into(),
                        _ => return,
                    }
                }
            }
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<BanTsComment>();
}
