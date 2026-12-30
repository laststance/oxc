use lazy_regex::Regex;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::Comment;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct SpacedComment(Box<Compiled>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
pub struct Config(Mode, Options);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a space or tab after `//` and `/*`.
    #[default]
    Always,
    /// Disallow a space or tab after `//` and `/*`.
    Never,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Options {
    /// Text that may repeat up to the end of a line instead of a space, such as `-`.
    exceptions: Option<Vec<String>>,
    /// Text that may sit between `//` or `/*` and the space, such as `/` in `///`.
    markers: Option<Vec<String>>,
    /// Settings for `//` comments.
    line: Option<LineOptions>,
    /// Settings for `/* */` comments.
    block: Option<BlockOptions>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct LineOptions {
    exceptions: Option<Vec<String>>,
    markers: Option<Vec<String>>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct BlockOptions {
    exceptions: Option<Vec<String>>,
    markers: Option<Vec<String>>,
    /// Whether the space before `*/` follows the same setting.
    balanced: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a space or tab right after `//` or `/*`.
    ///
    /// ### Why is this bad?
    ///
    /// A space sets the text of a comment apart from the comment marks, which reads better.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// //This is a comment
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// // This is a comment
    /// ```
    SpacedComment,
    eslint,
    style,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing after the `//` or `/*` in a comment.",
);

/// The regular expressions of the original for one kind of comment.
#[derive(Debug, Clone)]
struct Style {
    begin: Regex,
    end: Regex,
    capture_marker: Regex,
    has_exceptions: bool,
    markers: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Compiled {
    require_space: bool,
    balanced: bool,
    line: Style,
    block: Style,
}

impl Default for Compiled {
    fn default() -> Self {
        Self::new(&Config::default()).expect("the default patterns are valid")
    }
}

/// `\s` of a JavaScript regular expression. The one of the `regex` crate differs.
const SPACE: &str = r"[\t\n\x0B\x0C\r \u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]";

impl Compiled {
    fn new(Config(mode, options): &Config) -> Result<Self, lazy_regex::regex::Error> {
        let require_space = *mode == Mode::Always;
        let balanced = options.block.as_ref().is_some_and(|block| block.balanced);
        let style = |markers: Option<&Vec<String>>, exceptions: Option<&Vec<String>>| {
            Style::new(
                markers.or(options.markers.as_ref()),
                exceptions.or(options.exceptions.as_ref()),
                require_space,
                balanced,
            )
        };
        let line = options.line.as_ref();
        let block = options.block.as_ref();
        Ok(Self {
            require_space,
            balanced,
            line: style(
                line.and_then(|line| line.markers.as_ref()),
                line.and_then(|line| line.exceptions.as_ref()),
            )?,
            block: style(
                block.and_then(|block| block.markers.as_ref()),
                block.and_then(|block| block.exceptions.as_ref()),
            )?,
        })
    }
}

impl Style {
    fn new(
        markers: Option<&Vec<String>>,
        exceptions: Option<&Vec<String>>,
        require_space: bool,
        balanced: bool,
    ) -> Result<Self, lazy_regex::regex::Error> {
        let mut markers = markers.cloned().unwrap_or_default();
        // The marker of JSDoc comments
        if !markers.iter().any(|marker| marker == "*") {
            markers.push("*".to_string());
        }
        let exceptions = exceptions.map_or(&[][..], Vec::as_slice);
        let escaped: Vec<String> = markers
            .iter()
            .map(|marker| format!("(?:{})", lazy_regex::regex::escape(marker)))
            .collect();
        let joined = escaped.join("|");
        let exceptions_pattern = exceptions_pattern(exceptions);
        let begin = if require_space {
            format!("^(?:{joined})?{exceptions_pattern}")
        } else {
            format!("^({joined})?[ \t]+")
        };
        let end = if balanced && require_space {
            format!("{exceptions_pattern}$")
        } else {
            "[ \t]+$".to_string()
        };
        Ok(Self {
            begin: Regex::new(&begin)?,
            end: Regex::new(&end)?,
            capture_marker: Regex::new(&format!("^({joined})"))?,
            has_exceptions: !exceptions.is_empty(),
            markers,
        })
    }
}

/// A space, or one of the exceptions repeated up to the end of a line.
fn exceptions_pattern(exceptions: &[String]) -> String {
    if exceptions.is_empty() {
        return SPACE.to_string();
    }
    let repeated: Vec<String> = exceptions
        .iter()
        .map(|exception| format!("(?:{})+", lazy_regex::regex::escape(exception)))
        .collect();
    let repeated = if repeated.len() == 1 {
        repeated[0].clone()
    } else {
        format!("(?:{})", repeated.join("|"))
    };
    format!("(?:{SPACE}|{repeated}(?:$|[\\r\\n\\u{{2028}}\\u{{2029}}]))")
}

impl Rule for SpacedComment {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = serde_json::from_value::<TupleRuleConfig<Config>>(value)?.into_inner();
        // Only an enormous list of markers can be too large to compile
        let compiled = Compiled::new(&config).map_err(serde::de::Error::custom)?;
        Ok(Self(Box::new(compiled)))
    }

    fn run_once(&self, ctx: &LintContext) {
        for comment in ctx.comments() {
            self.check(comment, ctx);
        }
    }
}

impl SpacedComment {
    fn check(&self, comment: &Comment, ctx: &LintContext) {
        let Compiled { require_space, balanced, line, block } = &*self.0;
        let span = comment.span;
        let text = ctx.source_range(span);
        let is_block = comment.is_block();
        // `value` is the text of the comment, without its marks
        let (style, identifier, value) = if is_block {
            (block, "/*", &text[2..text.len().saturating_sub(2)])
        } else {
            // Scripts may also hold the HTML comments `<!--` and `-->`
            let marks = if text.starts_with("<!--") {
                4
            } else if text.starts_with("-->") {
                3
            } else {
                2
            };
            (line, "//", &text[marks..])
        };
        if value.is_empty() || style.markers.iter().any(|marker| marker == value) {
            return;
        }

        let begin = style.begin.captures(value);
        let end = style.end.find(value);
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let length = |found: &str| found.len() as u32;

        if *require_space {
            if begin.is_none() {
                let marker = style.capture_marker.find(value).map_or("", |found| found.as_str());
                let reference = format!("{identifier}{marker}");
                let message = if style.has_exceptions {
                    format!(
                        "Expected exception block, space or tab after '{reference}' in comment."
                    )
                } else {
                    format!("Expected space or tab after '{reference}' in comment.")
                };
                let offset = span.start + 2 + length(marker);
                ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
                    fixer.replace(Span::empty(offset), " ")
                });
            }
            if *balanced && is_block && end.is_none() {
                let offset = span.end - 2;
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Expected space or tab before '*/' in comment.")
                        .with_label(span),
                    |fixer| fixer.replace(Span::empty(offset), " "),
                );
            }
        } else {
            if let Some(begin) = begin {
                let marker = begin.get(1).map_or("", |group| group.as_str());
                let message = if marker.is_empty() {
                    format!("Unexpected space or tab after '{identifier}' in comment.")
                } else {
                    format!("Unexpected space or tab after marker ({marker}) in comment.")
                };
                let matched = length(begin.get(0).map_or("", |group| group.as_str()));
                let range = Span::new(span.start, span.start + 2 + matched);
                let replacement = format!("{identifier}{marker}");
                ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(span), |fixer| {
                    fixer.replace(range, replacement)
                });
            }
            if *balanced
                && is_block
                && let Some(end) = end
            {
                let range = Span::new(span.end - 2 - length(end.as_str()), span.end - 2);
                ctx.diagnostic_with_fix(
                    OxcDiagnostic::warn("Unexpected space or tab before '*/' in comment.")
                        .with_label(span),
                    |fixer| fixer.delete_range(range),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SpacedComment>();
}
