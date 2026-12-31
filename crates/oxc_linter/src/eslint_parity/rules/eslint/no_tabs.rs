use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::source_code::is_whitespace,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoTabs(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Allow tabs that only spaces and tabs come before.
    allow_indentation_tabs: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows all tab characters.
    ///
    /// ### Why is this bad?
    ///
    /// Editors show tabs at different widths, so aligned code moves.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var a =	2;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// var a = 2;
    /// ```
    NoTabs,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow all tabs.",
);

impl Rule for NoTabs {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        // Most files have no tab, and one search over all of them is cheaper than one per line
        if !ctx.source_text().contains('\t') {
            return;
        }
        for (start, text) in ctx.source_code().lines() {
            let mut at = 0;
            while let Some(found) = text[at..].find('\t') {
                let from = at + found;
                at = text.len() - text[from..].trim_start_matches('\t').len();
                if self.0.allow_indentation_tabs && text[..from].chars().all(is_whitespace) {
                    continue;
                }
                #[expect(clippy::cast_possible_truncation, reason = "files are under 4 GiB")]
                let span = Span::new(start + from as u32, start + at as u32);
                ctx.diagnostic(OxcDiagnostic::warn("Unexpected tab character.").with_label(span));
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoTabs>();
}
