use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{FunctionType, TSThisParameter, TSType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{function_head_span, upper_case_function_name},
        rule_options::{NumberOr, limit_of},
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

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum CountThis {
    /// `this` never counts.
    Never,
    /// `this: void` does not count.
    #[default]
    ExceptVoid,
    /// `this` counts like any parameter.
    Always,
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

/// Whether the type of `this` is `void`, which `except-void` does not count.
fn is_void(this: &TSThisParameter) -> bool {
    let mut kind = this.type_annotation.as_ref().map(|annotation| &annotation.type_annotation);
    while let Some(TSType::TSParenthesizedType(inner)) = kind {
        kind = Some(&inner.type_annotation);
    }
    matches!(kind, Some(TSType::TSVoidKeyword(_)))
}

impl Rule for MaxParams {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let (this, count) = match node.kind() {
            // An overload of a method has no body, and ESTree gives it another type
            AstKind::Function(function)
                if function.r#type != FunctionType::TSEmptyBodyFunctionExpression =>
            {
                (function.this_param.as_deref(), function.params.parameters_count())
            }
            AstKind::ArrowFunctionExpression(arrow) => (None, arrow.params.parameters_count()),
            AstKind::TSFunctionType(function) => {
                (function.this_param.as_deref(), function.params.parameters_count())
            }
            _ => return,
        };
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
        let counts_this = this.is_some_and(|this| match count_this {
            CountThis::Never => false,
            CountThis::ExceptVoid => !is_void(this),
            CountThis::Always => true,
        });
        let count = count as u64 + u64::from(counts_this);
        let Some(max) = max.filter(|max| count > *max) else { return };
        let name = upper_case_function_name(node, ctx);
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "{name} has too many parameters ({count}). Maximum allowed is {max}."
            ))
            .with_label(function_head_span(node, ctx)),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxParams>();
}
