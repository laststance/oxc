use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::{source_code::is_whitespace, utils::eslint_blocks::is_template},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMultipleEmptyLines(Box<Config>);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Most blank lines in a row.
    max: usize,
    /// Most blank lines at the end of the file, `max` if left out.
    #[serde(rename = "maxEOF")]
    max_eof: Option<usize>,
    /// Most blank lines at the start of the file, `max` if left out.
    #[serde(rename = "maxBOF")]
    max_bof: Option<usize>,
}

impl Default for Config {
    fn default() -> Self {
        Self { max: 2, max_eof: None, max_bof: None }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how many blank lines can follow each other.
    ///
    /// ### Why is this bad?
    ///
    /// Long runs of blank lines push related code apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var foo = 5;
    ///
    ///
    ///
    /// var bar = 3;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var foo = 5;
    ///
    /// var bar = 3;
    /// ```
    NoMultipleEmptyLines,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow multiple empty lines.",
);

impl Rule for NoMultipleEmptyLines {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let lines: Vec<(u32, &str)> = source_code.lines().collect();
        // The line break that ends the file does not start a blank line
        let count = if lines.last().is_some_and(|(_, text)| text.is_empty()) {
            lines.len() - 1
        } else {
            lines.len()
        };
        // Blank lines inside a template literal are part of its value
        let mut is_template_line = vec![false; lines.len()];
        for token in source_code.tokens().iter().filter(|token| is_template(token.kind())) {
            let first = source_code.line_of(token.start());
            let last = source_code.line_of(token.end());
            is_template_line[first..last].fill(true);
        }
        let Config { max, max_eof, max_bof } = *self.0;
        // Offset of a zero-based line, or the end of the text behind the last one
        let start_of = |line: usize| {
            if line < count {
                // Past the byte order mark on the first line, which a fix must keep
                lines[line].0
            } else {
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                let end = source_code.text().len() as u32;
                end
            }
        };

        // One-based line numbers of the lines that are not blank, then one past the end
        let filled = lines[..count]
            .iter()
            .enumerate()
            .filter(|(index, (_, text))| {
                !text.chars().all(is_whitespace) || is_template_line[*index]
            })
            .map(|(index, _)| index + 1)
            .chain([count + 1]);
        let mut last = 0;
        for line in filled {
            let blank = line - last - 1;
            let (allowed, place) = if last == 0 {
                (max_bof.unwrap_or(max), Place::Start)
            } else if line == count + 1 {
                (max_eof.unwrap_or(max), Place::End)
            } else {
                (max, Place::Between)
            };
            if blank > allowed {
                let message = match place {
                    Place::Start => format!(
                        "Too many blank lines at the beginning of file. Max of {allowed} allowed."
                    ),
                    Place::End => {
                        format!(
                            "Too many blank lines at the end of file. Max of {allowed} allowed."
                        )
                    }
                    Place::Between => {
                        let lines = if allowed == 1 { "line" } else { "lines" };
                        format!("More than {allowed} blank {lines} not allowed.")
                    }
                };
                let line_starts = source_code.line_starts();
                // A file without a final line break has no line behind its last one
                let end = line_starts.get(line - 1).copied().unwrap_or_else(|| start_of(count));
                let label = Span::new(line_starts[last + allowed], end);
                let removed = Span::new(start_of(last), start_of(line - allowed - 1));
                ctx.diagnostic_with_fix(OxcDiagnostic::warn(message).with_label(label), |fixer| {
                    fixer.delete_range(removed)
                });
            }
            last = line;
        }
    }
}

/// Where a run of blank lines sits, which picks its limit and message.
#[derive(Clone, Copy)]
enum Place {
    Start,
    Between,
    End,
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMultipleEmptyLines>();
}
