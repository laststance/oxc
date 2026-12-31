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
pub struct UnicodeBom(Mode);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require a byte order mark.
    Always,
    /// Disallow a byte order mark.
    #[default]
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires or disallows the Unicode byte order mark at the start of a file.
    ///
    /// ### Why is this bad?
    ///
    /// UTF-8 needs no byte order mark, and some tools read it as part of the code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `"always"`:
    /// ```js
    /// var abc;
    /// ```
    ///
    /// Examples of **correct** code for this rule with `"never"`:
    /// ```js
    /// var abc;
    /// ```
    UnicodeBom,
    eslint,
    restriction,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description = "Require or disallow Unicode byte order mark (BOM).",
);

impl Rule for UnicodeBom {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run_once(&self, ctx: &LintContext) {
        let mark = u32::from(ctx.source_text().starts_with('\u{feff}')) * 3;
        // The report sits behind the mark, so that a disable comment right behind it covers it
        let at = Span::empty(mark);
        match self.0 {
            Mode::Always if mark == 0 => ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Expected Unicode BOM (Byte Order Mark).").with_label(at),
                |fixer| fixer.replace(at, "\u{feff}"),
            ),
            Mode::Never if mark > 0 => ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Unexpected Unicode BOM (Byte Order Mark).").with_label(at),
                |fixer| fixer.delete_range(Span::new(0, mark)),
            ),
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<UnicodeBom>();
}
