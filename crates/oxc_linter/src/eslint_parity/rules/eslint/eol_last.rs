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
pub struct EolLast(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a line break at the end of the file.
    #[default]
    Always,
    /// Disallow a line break at the end of the file.
    Never,
    /// Old name of `always`.
    Unix,
    /// Like `always`, but the fix adds `\r\n`.
    Windows,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows a line break at the end of a file.
    ///
    /// ### Why is this bad?
    ///
    /// Many tools expect the final line break, and mixed files make noisy diffs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function f() {}
    /// ```
    /// <!-- oxfmt-ignore-end -->
    /// The block above ends the file without a line break.
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function f() {}
    ///
    /// ```
    EolLast,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow newline at the end of files.",
);

impl Rule for EolLast {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let text = source_code.text();
        // ESLint removes the byte order mark, so a file with nothing else is empty
        if text.is_empty() || text == "\u{feff}" {
            return;
        }
        #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
        let end = text.len() as u32;

        if self.0 == Mode::Never {
            if !text.ends_with('\n') {
                return;
            }
            let previous_line = source_code.line_span(source_code.line_count() - 2);
            // Every `\n` or `\r\n` at the end goes
            let mut kept = text;
            while let Some(shorter) = kept.strip_suffix('\n') {
                kept = shorter.strip_suffix('\r').unwrap_or(shorter);
            }
            #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
            let removed = Span::new(kept.len() as u32, end);
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Newline not allowed at end of file.")
                    .with_label(Span::new(previous_line.end, end)),
                |fixer| fixer.delete_range(removed),
            );
        } else if !text.ends_with('\n') {
            let line_break = if self.0 == Mode::Windows { "\r\n" } else { "\n" };
            let at = Span::empty(end);
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Newline required at end of file but not found.")
                    .with_label(at),
                |fixer| fixer.replace(at, line_break),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<EolLast>();
}
