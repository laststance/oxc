use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::function_head_span,
        estree_nodes::{is_expression, is_function, parent},
        rule_options::{NumberOr, limit_of},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MaxNestedCallbacks(Box<Config>);

type Config = NumberOr<Options>;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Older name of `max`.
    maximum: Option<u64>,
    /// Deepest level of callbacks that is allowed. Defaults to 10.
    max: Option<u64>,
    /// Also counts functions that are passed to `new`.
    check_constructor_call_callbacks: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how deep callbacks may be nested.
    ///
    /// ### Why is this bad?
    ///
    /// Deeply nested callbacks are hard to follow. Named functions or `async` code read better.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// foo(function () {
    ///   bar(function () {});
    /// });
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// foo(handleFoo);
    /// bar(function () {});
    /// ```
    MaxNestedCallbacks,
    eslint,
    pedantic,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum depth that callbacks can be nested.",
);

/// Whether the node is a function that is an argument of a call.
fn is_callback(node: &AstNode, with_constructors: bool, ctx: &LintContext) -> bool {
    if !is_function(node.kind()) {
        return false;
    }
    if matches!(node.kind(), AstKind::Function(function) if !function.is_expression()) {
        return false;
    }
    match parent(node.id(), ctx).kind() {
        AstKind::CallExpression(call) => !is_expression(&call.callee, node.id()),
        AstKind::NewExpression(call) => {
            with_constructors && !is_expression(&call.callee, node.id())
        }
        _ => false,
    }
}

impl Rule for MaxNestedCallbacks {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(node.kind(), AstKind::Function(_) | AstKind::ArrowFunctionExpression(_)) {
            return;
        }
        let (max, with_constructors) = match &*self.0 {
            Config::Number(max) => (Some(*max), false),
            Config::Object(options) => (
                limit_of(options.maximum, options.max, 10),
                options.check_constructor_call_callbacks,
            ),
        };
        let Some(max) = max else { return };
        if !is_callback(node, with_constructors, ctx) {
            return;
        }
        let depth = 1 + ctx
            .nodes()
            .ancestors(node.id())
            .filter(|around| is_callback(around, with_constructors, ctx))
            .count() as u64;
        if depth > max {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Too many nested callbacks ({depth}). Maximum allowed is {max}."
                ))
                .with_label(function_head_span(node, ctx)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxNestedCallbacks>();
}
