use rustc_hash::FxHashMap;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{function_head_span, upper_case_function_name},
        estree_nodes::is_function,
        rule_options::{NumberOr, limit_of},
    },
    rule::{Rule, TupleRuleConfig},
};

#[derive(Debug, Default, Clone)]
pub struct MaxStatements(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default)]
struct Config(Option<NumberOr<Limit>>, Option<Options>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Limit {
    /// Older name of `max`.
    maximum: Option<u64>,
    /// Most statements a function may hold. Defaults to 10.
    max: Option<u64>,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Options {
    /// Does not check the function if it is the only one at the top level of the file.
    ignore_top_level_functions: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the number of statements of a function, blocks inside of it included.
    ///
    /// ### Why is this bad?
    ///
    /// Functions with many statements tend to do several things at once.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// function foo() {
    ///   const a = 1;
    ///   const b = 2;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// function foo() {
    ///   const a = 1;
    /// }
    /// ```
    MaxStatements,
    eslint,
    style,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of statements in function blocks.",
);

/// The closest function or static block around a node, which collects its statements.
fn owner_of<'c, 'a>(node: NodeId, ctx: &'c LintContext<'a>) -> Option<&'c AstNode<'a>> {
    ctx.nodes()
        .ancestors(node)
        .find(|node| is_function(node.kind()) || matches!(node.kind(), AstKind::StaticBlock(_)))
}

/// Reports a function that holds more than `max` statements.
fn check<'a>(function: &AstNode<'a>, count: u64, max: u64, ctx: &LintContext<'a>) {
    if count > max {
        let name = upper_case_function_name(function, ctx);
        ctx.diagnostic(
            OxcDiagnostic::warn(format!(
                "{name} has too many statements ({count}). Maximum allowed is {max}."
            ))
            .with_label(function_head_span(function, ctx)),
        );
    }
}

impl Rule for MaxStatements {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<TupleRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let Config(limit, options) = &*self.0;
        let max = match limit {
            Some(NumberOr::Number(max)) => Some(*max),
            Some(NumberOr::Object(limit)) => limit_of(limit.maximum, limit.max, 10),
            None => Some(10),
        };
        let Some(max) = max else { return };
        let ignores_top_level =
            options.as_ref().is_some_and(|options| options.ignore_top_level_functions);

        let mut counts: FxHashMap<NodeId, u64> = FxHashMap::default();
        for node in ctx.nodes() {
            let length = match node.kind() {
                AstKind::BlockStatement(block) => block.body.len(),
                // ESTree keeps directives in the body
                AstKind::FunctionBody(body) => body.statements.len() + body.directives.len(),
                _ => continue,
            };
            if let Some(owner) = owner_of(node.id(), ctx) {
                *counts.entry(owner.id()).or_default() += length as u64;
            }
        }

        let mut top_level = vec![];
        for function in ctx.nodes() {
            if !is_function(function.kind()) {
                continue;
            }
            let count = counts.get(&function.id()).copied().unwrap_or_default();
            if ignores_top_level && owner_of(function.id(), ctx).is_none() {
                top_level.push((function, count));
            } else {
                check(function, count, max, ctx);
            }
        }
        // Only a single top level function is a wrapper around the whole file
        if top_level.len() != 1 {
            for (function, count) in top_level {
                check(function, count, max, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxStatements>();
}
