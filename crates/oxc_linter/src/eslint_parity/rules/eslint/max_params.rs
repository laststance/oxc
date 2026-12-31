use oxc_ast::AstKind;
use oxc_macros::declare_oxc_lint;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        rule_options::{NumberOr, limit_of},
        typescript_extends::{CountThis, check_max_params},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MaxParams(Box<Config>);

type Config = NumberOr<Options>;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Older name of `max`.
    maximum: Option<u64>,
    /// Most parameters a function may take. Defaults to 3.
    max: Option<u64>,
    /// Older form of `countThis`. `true` means `"always"`.
    count_void_this: Option<bool>,
    /// Whether a `this` parameter counts.
    count_this: Option<CountThis>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the number of parameters of a function.
    ///
    /// ### Why is this bad?
    ///
    /// A long list of parameters is easy to pass in the wrong order. One object with names is safer.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with the default limit of 3:
    /// ```js
    /// function foo(a, b, c, d) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function foo(a, b, c) {}
    /// ```
    MaxParams,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of parameters in function definitions.",
);

impl Rule for MaxParams {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) | AstKind::TSFunctionType(_)
        ) {
            return;
        }
        let (max, count_this) = match &*self.0 {
            Config::Number(max) => (Some(*max), CountThis::default()),
            Config::Object(options) => (
                limit_of(options.maximum, options.max, 3),
                options.count_this.unwrap_or(match options.count_void_this {
                    Some(true) => CountThis::Always,
                    _ => CountThis::ExceptVoid,
                }),
            ),
        };
        check_max_params(node, max, count_this, ctx);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxParams>();
}
