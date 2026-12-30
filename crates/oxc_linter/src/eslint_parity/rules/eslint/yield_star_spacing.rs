use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::Span;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_blocks::StarPreset,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct YieldStarSpacing(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(untagged)]
enum Config {
    /// A named style.
    Preset(StarPreset),
    /// A setting per side.
    Sides(Sides),
}

impl Default for Config {
    fn default() -> Self {
        Self::Preset(StarPreset::After)
    }
}

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Sides {
    before: Option<bool>,
    after: Option<bool>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Enforces spacing around the `*` in `yield*` expressions.
    ///
    /// ### Why is this bad?
    ///
    /// Mixed spacing makes delegation harder to tell from a plain `yield`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// function *f() { yield *g(); }
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function *f() { yield* g(); }
    /// ```
    YieldStarSpacing,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Require or disallow spacing around the `*` in `yield*` expressions.",
);

impl Rule for YieldStarSpacing {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::YieldExpression(expression) = node.kind() else { return };
        if !expression.delegate {
            return;
        }
        let (before, after) = match self.0 {
            Config::Preset(preset) => {
                let sides = preset.sides();
                (Some(sides.before), Some(sides.after))
            }
            // A side that is left out matches nothing, so the original always reports it
            Config::Sides(sides) => (sides.before, sides.after),
        };
        let source_code = ctx.source_code();
        let [keyword, star, argument, ..] = source_code.tokens_in(expression.span) else { return };

        for (is_after, expected, left, right) in
            [(false, before, keyword, star), (true, after, star, argument)]
        {
            if Some(source_code.is_space_between(left.end(), right.start())) == expected {
                continue;
            }
            let required = expected == Some(true);
            let message = match (required, is_after) {
                (true, false) => "Missing space before *.",
                (true, true) => "Missing space after *.",
                (false, false) => "Unexpected space before *.",
                (false, true) => "Unexpected space after *.",
            };
            let gap = Span::new(left.end(), right.start());
            ctx.diagnostic_with_fix(
                OxcDiagnostic::warn(message).with_label(star.span()),
                |fixer| {
                    if !required {
                        fixer.delete_range(gap)
                    } else if is_after {
                        fixer.insert_text_after_range(star.span(), " ")
                    } else {
                        fixer.insert_text_before_range(star.span(), " ")
                    }
                },
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<YieldStarSpacing>();
}
