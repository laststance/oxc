use rustc_hash::FxHashSet;
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        source_code::is_whitespace,
        utils::{
            eslint_a::{NumberOr, function_head_span, upper_case_function_name},
            estree_nodes::{is_expression, is_function, parent},
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MaxLinesPerFunction(Box<Config>);

type Config = NumberOr<Options>;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Most lines a function may hold. Defaults to 50.
    max: Option<u64>,
    /// Leaves out lines that hold only comments.
    #[serde(rename = "skipComments")]
    skip_comments: bool,
    /// Leaves out empty lines and lines of spaces.
    #[serde(rename = "skipBlankLines")]
    skip_blank_lines: bool,
    /// Also checks functions that are called right where they are written.
    #[serde(rename = "IIFEs")]
    iifes: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the number of lines of a function.
    ///
    /// ### Why is this bad?
    ///
    /// Long functions tend to do several things, which makes them hard to name, test and change.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 2 }`:
    /// ```js
    /// function foo() {
    ///   const x = 0;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 3 }`:
    /// ```js
    /// function foo() {
    ///   const x = 0;
    /// }
    /// ```
    MaxLinesPerFunction,
    eslint,
    pedantic,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum number of lines of code in a function.",
);

/// Zero-based lines that hold a comment and no code.
fn comment_only_lines(ctx: &LintContext) -> FxHashSet<usize> {
    let source_code = ctx.source_code();
    let mut lines = FxHashSet::default();
    for comment in source_code.comment_spans() {
        let mut start = source_code.line_of(comment.start);
        let mut end = source_code.line_of(comment.end) + 1;
        if source_code
            .token_before(comment.start)
            .is_some_and(|token| source_code.is_same_line(token.end(), comment.start))
        {
            start += 1;
        }
        if source_code
            .token_after(comment.end)
            .is_some_and(|token| source_code.is_same_line(comment.end, token.start()))
        {
            end -= 1;
        }
        lines.extend(start..end);
    }
    lines
}

/// The node whose lines count: the property for a method, getter or setter, else the function.
fn measured_node<'c, 'a>(function: &'c AstNode<'a>, ctx: &'c LintContext<'a>) -> &'c AstNode<'a> {
    let around = parent(function.id(), ctx);
    let is_embedded = match around.kind() {
        AstKind::MethodDefinition(method) => method.value.node_id() == function.id(),
        AstKind::ObjectMethodProperty(method) => method.value.node_id() == function.id(),
        _ => false,
    };
    if is_embedded { around } else { function }
}

/// Whether the function is called right where it is written.
fn is_iife(node: &AstNode, ctx: &LintContext) -> bool {
    let is_expression_function = match node.kind() {
        AstKind::Function(function) => function.is_expression(),
        AstKind::ArrowFunctionExpression(_) => true,
        _ => false,
    };
    is_expression_function
        && matches!(
            parent(node.id(), ctx).kind(),
            AstKind::CallExpression(call) if is_expression(&call.callee, node.id())
        )
}

impl Rule for MaxLinesPerFunction {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let (max, skip_comments, skip_blank_lines, iifes) = match &*self.0 {
            Config::Number(max) => (*max, false, false, false),
            Config::Object(options) => (
                options.max.unwrap_or(50),
                options.skip_comments,
                options.skip_blank_lines,
                options.iifes,
            ),
        };
        let source_code = ctx.source_code();
        // For each line, how many lines up to it count, so one function takes two lookups
        let comments = if skip_comments { comment_only_lines(ctx) } else { FxHashSet::default() };
        let mut counted = 0;
        let counts: Vec<u64> = std::iter::once(0)
            .chain(source_code.lines().enumerate().map(|(line, (_, text))| {
                let is_skipped = comments.contains(&line)
                    || (skip_blank_lines && text.trim_matches(is_whitespace).is_empty());
                counted += u64::from(!is_skipped);
                counted
            }))
            .collect();
        for function in ctx.nodes() {
            if !is_function(function.kind()) {
                continue;
            }
            let node = measured_node(function, ctx);
            if !iifes && is_iife(node, ctx) {
                continue;
            }
            let span = node.span();
            let lines =
                counts[source_code.line_of(span.end) + 1] - counts[source_code.line_of(span.start)];
            if lines > max {
                let name = upper_case_function_name(function, ctx);
                ctx.diagnostic(
                    OxcDiagnostic::warn(format!(
                        "{name} has too many lines ({lines}). Maximum allowed is {max}."
                    ))
                    .with_label(function_head_span(function, ctx)),
                );
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxLinesPerFunction>();
}
