use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct LinebreakStyle(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Lines end with `\n`.
    #[default]
    Unix,
    /// Lines end with `\r\n`.
    Windows,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces one kind of line break.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed line breaks make diffs noisy across operating systems.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule, where lines end with `\r\n`:
    /// ```js
    /// var a = 'a';
    /// ```
    ///
    /// Examples of **correct** code for this rule, where lines end with `\n`:
    /// ```js
    /// var a = 'a';
    /// ```
    LinebreakStyle,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce consistent linebreak style.",
);

impl Rule for LinebreakStyle {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let (expected, message) = match self.0 {
            Mode::Unix => ("\n", "Expected linebreaks to be 'LF' but found 'CRLF'."),
            Mode::Windows => ("\r\n", "Expected linebreaks to be 'CRLF' but found 'LF'."),
        };
        for line in 0..source_code.line_count() - 1 {
            let next_start = source_code.line_starts()[line + 1];
            // The break sits between the end of this line and the start of the next one
            let line_break = Span::new(source_code.line_span(line).end, next_start);
            if source_code.text_of(line_break) == expected {
                continue;
            }
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(line_break),
                |fixer| fixer.replace(line_break, expected),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<LinebreakStyle>();
}
