use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes::is_function,
        rule_options::{NumberOr, limit_of},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct MaxDepth(Box<Config>);

type Config = NumberOr<Options>;

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
struct Options {
    /// Older name of `max`.
    maximum: Option<u64>,
    /// Deepest level of blocks that is allowed. Defaults to 4.
    max: Option<u64>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Limits how deep blocks may be nested in a function.
    ///
    /// ### Why is this bad?
    ///
    /// Each level of nesting is one more condition to keep in mind while reading.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// function f() {
    ///   if (a) {
    ///     if (b) {}
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule with `{ "max": 1 }`:
    /// ```js
    /// function f() {
    ///   if (a) {}
    ///   if (b) {}
    /// }
    /// ```
    MaxDepth,
    eslint,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce a maximum depth that blocks can be nested.",
);

/// Length of the keyword of a statement that adds a level, or `None` for other nodes.
fn keyword_length(kind: AstKind) -> Option<u32> {
    Some(match kind {
        AstKind::IfStatement(_) | AstKind::DoWhileStatement(_) => 2,
        AstKind::TryStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_) => 3,
        AstKind::WithStatement(_) => 4,
        AstKind::WhileStatement(_) => 5,
        AstKind::SwitchStatement(_) => 6,
        _ => return None,
    })
}

/// Whether the node is the `if` of an `else if`, which stays on the level of the first `if`.
fn is_else_if(kind: AstKind, around: AstKind) -> bool {
    matches!(kind, AstKind::IfStatement(_))
        && matches!(
            around,
            AstKind::IfStatement(statement)
                if statement.alternate.as_ref().map(Statement::node_id) == Some(kind.node_id())
        )
}

/// How many levels a node and the ones around it add, up to the function that holds them.
fn depth_of(node: NodeId, ctx: &LintContext) -> u64 {
    let nodes = ctx.nodes();
    let mut kind = nodes.kind(node);
    let mut depth = 0;
    for around in nodes.ancestors(node).map(AstNode::kind) {
        if keyword_length(kind).is_some() && !is_else_if(kind, around) {
            depth += 1;
        }
        if is_function(around) || matches!(around, AstKind::StaticBlock(_) | AstKind::Program(_)) {
            break;
        }
        kind = around;
    }
    depth
}

impl Rule for MaxDepth {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if !matches!(
            node.kind(),
            AstKind::IfStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::TryStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::WithStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::SwitchStatement(_)
        ) {
            return;
        }
        let Some(length) = keyword_length(node.kind()) else { return };
        let max = match &*self.0 {
            Config::Number(max) => Some(*max),
            Config::Object(options) => limit_of(options.maximum, options.max, 4),
        };
        let Some(max) = max else { return };
        if is_else_if(node.kind(), ctx.nodes().parent_kind(node.id())) {
            return;
        }
        let depth = depth_of(node.id(), ctx);
        if depth > max {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!(
                    "Blocks are nested too deeply ({depth}). Maximum allowed is {max}."
                ))
                .with_label(Span::sized(node.span().start, length)),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<MaxDepth>();
}
