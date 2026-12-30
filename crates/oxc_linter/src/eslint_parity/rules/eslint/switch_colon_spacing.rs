use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::{Kind, Token};
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{SourceCode, utils::eslint_blocks::switch_case_colon},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct SwitchColonSpacing(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Require a space before the colon.
    before: bool,
    /// Require a space after the colon.
    after: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { before: false, after: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing around the colon of `case` and `default`.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing makes the cases of a `switch` look uneven.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// switch (a) { case 0 :break; }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// switch (a) { case 0: break; }
    /// ```
    SwitchColonSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce spacing around colons of switch statements.",
);

impl Rule for SwitchColonSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SwitchCase(case) = node.kind() else { return };
        let source_code = ctx.source_code();
        let Some(colon) = switch_case_colon(&source_code, case) else { return };
        let (Some(before), Some(after)) =
            (source_code.token_before(colon.start()), source_code.token_after(colon.end()))
        else {
            return;
        };

        if !is_valid(before, colon, self.0.before, &source_code) {
            let message = if self.0.before {
                "Expected space(s) before this colon."
            } else {
                "Unexpected space(s) before this colon."
            };
            report(message, colon, (before, colon), self.0.before, &source_code, ctx);
        }
        if !is_valid(colon, after, self.0.after, &source_code) {
            let message = if self.0.after {
                "Expected space(s) after this colon."
            } else {
                "Unexpected space(s) after this colon."
            };
            report(message, colon, (colon, after), self.0.after, &source_code, ctx);
        }
    }
}

/// Whether one side of a case colon is fine, `isValidSpacing` in the original.
fn is_valid(left: &Token, right: &Token, spaced: bool, source_code: &SourceCode<'_>) -> bool {
    right.kind() == Kind::RCurly
        || !source_code.is_same_line(left.end(), right.start())
        || source_code.is_space_between(left.end(), right.start()) == spaced
}

/// Reports one side of the colon. The fix leaves comments alone.
fn report(
    message: &'static str,
    colon: &Token,
    (left, right): (&Token, &Token),
    spaced: bool,
    source_code: &SourceCode<'_>,
    ctx: &LintContext<'_>,
) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(colon.span());
    if source_code.comments_exist_between(left.end(), right.start()) {
        ctx.diagnostic(diagnostic);
    } else if spaced {
        ctx.diagnostic_with_fix(diagnostic, |fixer| {
            fixer.insert_text_after_range(left.span(), " ")
        });
    } else {
        let gap = Span::new(left.end(), right.start());
        ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.delete_range(gap));
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<SwitchColonSpacing>();
}
