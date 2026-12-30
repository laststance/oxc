use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{BindingPattern, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_blocks::is_parenthesised,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct NoConfusingArrow(Config);

#[derive(Debug, Clone, Copy, Deserialize, JsonSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
struct Config {
    /// Accept a conditional body in parentheses.
    allow_parens: bool,
    /// Only check arrows with one plain parameter.
    only_one_simple_param: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self { allow_parens: true, only_one_simple_param: false }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows arrow functions that look like a comparison.
    ///
    /// ### Why is this bad?
    ///
    /// `a => a ? b : c` can be read as `a <= a ? b : c`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var x = a => 1 ? 2 : 3;
    /// ```
    /// <!-- oxfmt-ignore-end -->
    ///
    /// Examples of **correct** code for this rule:
    /// <!-- oxfmt-ignore-start -->
    /// ```js
    /// var x = a => (1 ? 2 : 3);
    /// ```
    /// <!-- oxfmt-ignore-end -->
    NoConfusingArrow,
    eslint,
    style,
    tokens,
    fix = fix,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow arrow functions where they could be confused with comparisons.",
);

impl Rule for NoConfusingArrow {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ArrowFunctionExpression(function) = node.kind() else { return };
        // A block body is no expression, so it cannot be mistaken
        let Some(body) = function.body.as_expression().map(Expression::without_parentheses) else {
            return;
        };
        if !matches!(body, Expression::ConditionalExpression(_)) {
            return;
        }
        let source_code = ctx.source_code();
        if self.0.allow_parens && is_parenthesised(&source_code, body.span()) {
            return;
        }
        let params = &function.params;
        let has_one_name = params.rest.is_none()
            && matches!(params.items.as_slice(), [parameter]
                if parameter.initializer.is_none()
                    && matches!(parameter.pattern, BindingPattern::BindingIdentifier(_)));
        if self.0.only_one_simple_param && !has_one_name {
            return;
        }
        let diagnostic =
            OxcDiagnostic::warn("Arrow function used ambiguously with a conditional expression.")
                .with_label(function.span);
        // Without `allowParens`, parentheses would not satisfy the rule
        if self.0.allow_parens {
            let text = format!("({})", source_code.text_of(body.span()));
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(body.span(), text));
        } else {
            ctx.diagnostic(diagnostic);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoConfusingArrow>();
}
