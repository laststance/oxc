use schemars::JsonSchema;
use serde::Deserialize;

use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    context::LintContext,
    eslint_parity::utils::eslint_blocks::is_template,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct TemplateCurlySpacing(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Mode {
    /// Require spaces inside `${}`.
    Always,
    /// Disallow spaces inside `${}`.
    #[default]
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing inside the `${}` of template literals.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing makes template literals harder to read.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const a = `hello, ${ name }`;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const a = `hello, ${name}`;
    /// ```
    TemplateCurlySpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Mode,
    version = "1.100.0",
    short_description =
        "Require or disallow spacing around embedded expressions of template strings.",
);

impl Rule for TemplateCurlySpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run_once(&self, ctx: &LintContext<'_>) {
        let source_code = ctx.source_code();
        let always = self.0 == Mode::Always;
        // Each part of a template literal is one token
        for token in source_code.tokens().iter().filter(|token| is_template(token.kind())) {
            let value = source_code.value(token);

            // A part that starts with `}` closes an interpolation
            if value.starts_with('}')
                && let Some(previous) = source_code.token_or_comment_before(token.start())
                && source_code.is_same_line(previous.end, token.start())
            {
                let has_space = source_code.is_space_between(previous.end, token.start());
                if always && !has_space {
                    let brace = Span::sized(token.start(), 1);
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn("Expected space(s) before '}'.").with_label(brace),
                        |fixer| fixer.insert_text_before_range(token.span(), " "),
                    );
                } else if !always && has_space {
                    let gap = Span::new(previous.end, token.start());
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn("Unexpected space(s) before '}'.").with_label(gap),
                        |fixer| fixer.delete_range(gap),
                    );
                }
            }
            // A part that ends with `${` opens one
            if value.ends_with("${")
                && let Some(next) = source_code.token_or_comment_after(token.end())
                && source_code.is_same_line(token.end(), next.start)
            {
                let has_space = source_code.is_space_between(token.end(), next.start);
                if always && !has_space {
                    let brace = Span::new(token.end() - 2, token.end());
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn("Expected space(s) after '${'.").with_label(brace),
                        |fixer| fixer.insert_text_after_range(token.span(), " "),
                    );
                } else if !always && has_space {
                    let gap = Span::new(token.end(), next.start);
                    ctx.diagnostic_with_fix(
                        OxcDiagnostic::warn("Unexpected space(s) after '${'.").with_label(gap),
                        |fixer| fixer.delete_range(gap),
                    );
                }
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<TemplateCurlySpacing>();
}
