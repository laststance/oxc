use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::FunctionType};
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript_extends::{CountThis, check_max_params},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct MaxParams(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Counts `this: void` as a parameter.
    count_void_this: Option<bool>,
    /// Most parameters that a function may have.
    max: Option<u32>,
    /// Older name of `max`.
    maximum: Option<u32>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the number of parameters of a function.
    ///
    /// ### Why is this bad?
    ///
    /// Functions with many parameters are hard to call right.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// function f(a: number, b: number, c: number, d: number) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// function f(options: { a: number; b: number }) {}
    /// ```
    MaxParams,
    typescript,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of parameters in function definitions.",
);

impl Rule for MaxParams {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::ArrowFunctionExpression(_) | AstKind::TSFunctionType(_) | AstKind::Function(_)
        ) || matches!(node.kind(), AstKind::Function(function)
            if function.r#type == FunctionType::TSEmptyBodyFunctionExpression)
        {
            return;
        }
        // The core rule reads `maximum || max`, so a lone `maximum: 0` sets no limit at all
        let max = if self.0.max.is_none() && self.0.maximum.is_none() {
            Some(3)
        } else {
            self.0.maximum.filter(|&maximum| maximum != 0).or(self.0.max)
        };
        // With `countVoidThis` off, the extension drops a leading `this: void` on its own
        let count_this = if self.0.count_void_this == Some(true) {
            CountThis::Always
        } else {
            CountThis::ExceptVoid
        };
        check_max_params(node, max.map(f64::from), count_this, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxParams>();
}
