use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ArrowSpacing(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Config {
    /// Require a space before `=>`.
    before: bool,
    /// Require a space after `=>`.
    after: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { before: true, after: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing before and after the arrow of an arrow function.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing around `=>` makes parameters and body harder to tell apart.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// const f = ()=>1;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// const f = () => 1;
    /// ```
    ArrowSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce consistent spacing before and after the arrow in arrow functions.",
);

impl Rule for ArrowSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ArrowFunctionExpression(function) = node.kind() else { return };
        let source_code = ctx.source_code();
        let Some(arrow) = source_code.token_before_of(function.body.span().start, Kind::Arrow)
        else {
            return;
        };
        let (Some(before), Some(after)) =
            (source_code.token_before(arrow.start()), source_code.token_after(arrow.end()))
        else {
            return;
        };
        // A comment counts as a space here
        let gap_before = Span::new(before.end(), arrow.start());
        let gap_after = Span::new(arrow.end(), after.start());

        if self.0.before && gap_before.is_empty() {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing space before =>.").with_label(before.span()),
                |fixer| fixer.insert_text_before_range(arrow.span(), " "),
            );
        } else if !self.0.before && !gap_before.is_empty() {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Unexpected space before =>.").with_label(before.span()),
                |fixer| fixer.delete_range(gap_before),
            );
        }

        if self.0.after && gap_after.is_empty() {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Missing space after =>.").with_label(after.span()),
                |fixer| fixer.insert_text_after_range(arrow.span(), " "),
            );
        } else if !self.0.after && !gap_after.is_empty() {
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn("Unexpected space after =>.").with_label(after.span()),
                |fixer| fixer.delete_range(gap_after),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ArrowSpacing>();
}
