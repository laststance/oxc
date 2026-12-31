use std::cmp::Reverse;

use rustc_hash::{FxHashMap, FxHashSet};
use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::AstKind;
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Token;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{function_head_span, upper_case_function_name},
        estree_nodes::{default_value, is_expression, is_function, parent},
        rule_options::{NumberOr, limit_of},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct Complexity(Box<Config>);

type Config = NumberOr<Options>;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Older name of `max`.
    maximum: Option<u64>,
    /// Highest complexity that is allowed. Defaults to 20.
    max: Option<u64>,
    /// How `switch` counts.
    variant: Variant,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum Variant {
    /// Every `case` adds one.
    #[default]
    Classic,
    /// The whole `switch` adds one.
    Modified,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits the cyclomatic complexity of a function, which is the number of paths through it.
    ///
    /// ### Why is this bad?
    ///
    /// Each path needs its own test, and code with many of them is hard to follow.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// function a(x) {
    ///   return x ? 1 : 2;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 2 }`:
    /// ```js
    /// function a(x) {
    ///   return x ? 1 : 2;
    /// }
    /// ```
    Complexity,
    eslint,
    restriction,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum cyclomatic complexity allowed in a program.",
);

/// Whether the node adds one path to the function that holds it.
fn adds_path(kind: AstKind, variant: Variant) -> bool {
    match kind {
        AstKind::CatchClause(_)
        | AstKind::ConditionalExpression(_)
        | AstKind::LogicalExpression(_)
        | AstKind::ForStatement(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::IfStatement(_)
        | AstKind::WhileStatement(_)
        | AstKind::DoWhileStatement(_) => true,
        AstKind::SwitchCase(case) => variant == Variant::Classic && case.test.is_some(),
        AstKind::SwitchStatement(_) => variant == Variant::Modified,
        AstKind::AssignmentExpression(assignment) => assignment.operator.is_logical(),
        AstKind::StaticMemberExpression(member) => member.optional,
        AstKind::ComputedMemberExpression(member) => member.optional,
        AstKind::PrivateFieldExpression(member) => member.optional,
        AstKind::CallExpression(call) => call.optional,
        // A default value, which ESTree wraps in an `AssignmentPattern`
        kind => default_value(kind).is_some(),
    }
}

/// Whether the node is the value of a class field, which ESLint runs as a function of its own.
fn is_field_value(node: NodeId, ctx: &LintContext) -> bool {
    matches!(
        parent(node, ctx).kind(),
        AstKind::PropertyDefinition(property)
            if property.value.as_ref().is_some_and(|value| is_expression(value, node))
    )
}

/// The function, static block or class field value whose paths a node belongs to.
///
/// @returns The node, and `true` if it is the class field value. `None` at the top level.
fn code_path_of(node: &AstNode, ctx: &LintContext) -> Option<(NodeId, bool)> {
    let nodes = ctx.nodes();
    for current in std::iter::once(node).chain(nodes.ancestors(node.id())) {
        // A function that is a field value runs inside of the path of the field
        if is_function(current.kind()) || matches!(current.kind(), AstKind::StaticBlock(_)) {
            return Some((current.id(), false));
        }
        if !matches!(current.kind(), AstKind::ParenthesizedExpression(_))
            && is_field_value(current.id(), ctx)
        {
            return Some((current.id(), true));
        }
    }
    None
}

impl Rule for Complexity {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        let (max, variant) = match &*self.0 {
            Config::Number(max) => (Some(*max), Variant::Classic),
            Config::Object(options) => {
                (limit_of(options.maximum, options.max, 20), options.variant)
            }
        };
        let Some(max) = max else { return };

        // Paths beyond the first, by the node and whether it counts as a field value
        let mut paths: FxHashMap<(NodeId, bool), u64> = FxHashMap::default();
        for node in ctx.nodes() {
            if adds_path(node.kind(), variant)
                && let Some(owner) = code_path_of(node, ctx)
            {
                *paths.entry(owner).or_default() += 1;
            }
        }

        // Every code path has one path, so with a limit only those that got more can be over it
        let candidates: Vec<&AstNode> = if max == 0 {
            ctx.nodes().iter().collect()
        } else {
            let over = paths.iter().filter(|(_, added)| **added + 1 > max);
            // A function that is a field value can be in there twice
            let nodes: FxHashSet<NodeId> = over.map(|((node, _), _)| *node).collect();
            nodes.into_iter().map(|node| ctx.nodes().get_node(node)).collect()
        };

        // Where each code path ends, its node, and what to report there
        let mut reports = vec![];
        for node in candidates {
            let kind = node.kind();
            if matches!(kind, AstKind::ParenthesizedExpression(_)) {
                continue;
            }
            let is_value = is_field_value(node.id(), ctx);
            let complexity =
                |is_value: bool| 1 + paths.get(&(node.id(), is_value)).copied().unwrap_or_default();
            let order = (node.span().end, Reverse(node.id()));
            // A function as a field value is both the function and the field
            if is_function(kind) && complexity(false) > max {
                let name = upper_case_function_name(node, ctx);
                let span = function_head_span(node, ctx);
                reports.push((order, name, complexity(false), span));
            }
            if matches!(kind, AstKind::StaticBlock(_)) && complexity(false) > max {
                // `static`, or a modifier that only `tsc` refuses
                let first = ctx.source_code().first_token(node.span());
                let span = first.map_or(node.span(), Token::span);
                reports.push((order, "Class static block".to_string(), complexity(false), span));
            }
            // The paths of a function count for itself, never for the field
            let value_complexity = if is_function(kind) { 1 } else { complexity(true) };
            if is_value && value_complexity > max {
                let name = "Class field initializer".to_string();
                reports.push((order, name, value_complexity, node.span()));
            }
        }
        // A code path reports when it ends, so an inner one comes before the one around it. Two of
        // them can point at the same place
        reports.sort_by_key(|(order, ..)| *order);
        for (_, name, complexity, span) in reports {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "{name} has a complexity of {complexity}. Maximum allowed is {max}."
                ))
                .with_label(span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<Complexity>();
}
