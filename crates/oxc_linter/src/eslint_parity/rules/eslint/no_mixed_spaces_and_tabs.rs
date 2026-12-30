use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_blocks::is_template,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoMixedSpacesAndTabs(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// The old spelling: `true` means `smart-tabs`.
    Flag(bool),
    Named(SmartTabs),
}

impl Default for Config {
    fn default() -> Self {
        Self::Flag(false)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
enum SmartTabs {
    /// Allow spaces after the tabs that indent a line.
    #[serde(rename = "smart-tabs")]
    SmartTabs,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows indentation that mixes spaces and tabs.
    ///
    /// ### Why is this bad?
    ///
    /// The line lines up differently in every editor.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function add(x, y) {
    /// 	  return x + y;
    /// }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function add(x, y) {
    ///   return x + y;
    /// }
    /// ```
    NoMixedSpacesAndTabs,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow mixed spaces and tabs for indentation.",
);

/// Length of the indentation up to the first mix, the match of the original's two patterns.
fn mixed_length(line: &str, smart_tabs: bool) -> Option<usize> {
    let bytes = line.as_bytes();
    let run =
        |from: usize, byte: u8| bytes[from..].iter().take_while(|found| **found == byte).count();
    let end = if smart_tabs {
        // Tabs, then spaces, then a tab
        let tabs = run(0, b'\t');
        let spaces = run(tabs, b' ');
        (spaces > 0).then_some(tabs + spaces).filter(|end| bytes.get(*end) == Some(&b'\t'))
    } else {
        // A run of one of the two, then the other
        let first = *bytes.first().filter(|byte| matches!(byte, b' ' | b'\t'))?;
        let end = run(0, first);
        bytes.get(end).filter(|byte| matches!(byte, b' ' | b'\t')).map(|_| end)
    };
    end.map(|end| end + 1)
}

impl Rule for NoMixedSpacesAndTabs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let smart_tabs = matches!(self.0, Config::Flag(true) | Config::Named(SmartTabs::SmartTabs));
        let source_code = ctx.source_code();
        // Every line of a comment after its first one
        let mut comment_lines = FxHashSet::default();
        for comment in source_code.comments() {
            let first = source_code.line_of(comment.span.start);
            let last = source_code.line_of(comment.span.end);
            comment_lines.extend(first + 1..=last);
        }
        let tokens = source_code.tokens();

        for (line, (start, text)) in source_code.lines().enumerate() {
            let Some(length) = mixed_length(text, smart_tabs) else { continue };
            if comment_lines.contains(&line) {
                continue;
            }
            #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
            let span = Span::new(start + length as u32 - 2, start + length as u32);
            // Indentation inside a string or a template literal is part of its value
            let token = tokens.get(tokens.partition_point(|token| token.end() <= span.start));
            if token.is_some_and(|token| {
                token.start() <= span.start
                    && (token.kind() == Kind::Str || is_template(token.kind()))
            }) {
                continue;
            }
            ctx.diagnostic(OxcDiagnostic::warn("Mixed spaces and tabs.").with_label(span));
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoMixedSpacesAndTabs>();
}
