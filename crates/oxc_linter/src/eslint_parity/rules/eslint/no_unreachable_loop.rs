use oxc_ast::{AstKind, AstType, ast::Statement};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::Span;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        code_path::{CodePathRule, CurrentPath},
        estree_nodes::parent,
    },
    rule::{DefaultRuleConfig, Rule},
};

/// The five kinds of loops, by the names that ESTree gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[expect(clippy::enum_variant_names, reason = "the option has these names")]
enum LoopType {
    WhileStatement,
    DoWhileStatement,
    ForStatement,
    ForInStatement,
    ForOfStatement,
}

#[derive(Debug, Default, Clone)]
pub struct NoUnreachableLoop(Box<NoUnreachableLoopConfig>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct NoUnreachableLoopConfig {
    /// Loops that the rule does not check.
    ignore: Vec<LoopType>,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows loops whose body always leaves the loop in the first round.
    ///
    /// ### Why is this bad?
    ///
    /// Such a loop never runs twice. Often a `return` or a `break` misses its condition.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// for (const user of users) {
    ///   return user.id === id;
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// for (const user of users) {
    ///   if (user.id === id) {
    ///     return true;
    ///   }
    /// }
    /// ```
    NoUnreachableLoop,
    eslint,
    nursery,
    config = NoUnreachableLoopConfig,
    version = "1.100.0",
    short_description = "Disallow loops with a body that allows only one iteration.",
);

/// A loop around the current place.
struct Loop<'a> {
    span: Span,
    label: Option<&'a str>,
    body: NodeId,
    /// How many segments of a `continue` lead to the next round. In `finally`, two segments run
    /// side by side: the first for the normal path, the second for the one that leaves the function.
    paths: usize,
    /// Whether the rule checks it. Code has to reach it, and the option must not leave it out.
    is_checked: bool,
    /// Whether code can reach its end or a `continue`, which leads to the next round.
    runs_again: bool,
}

struct Checker<'c, 'a> {
    ctx: &'c LintContext<'a>,
    ignore: &'c [LoopType],
    loops: Vec<Loop<'a>>,
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn enter_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        let (loop_type, span, body) = match node {
            AstKind::WhileStatement(it) => (LoopType::WhileStatement, it.span, &it.body),
            AstKind::DoWhileStatement(it) => (LoopType::DoWhileStatement, it.span, &it.body),
            AstKind::ForStatement(it) => (LoopType::ForStatement, it.span, &it.body),
            AstKind::ForInStatement(it) => (LoopType::ForInStatement, it.span, &it.body),
            AstKind::ForOfStatement(it) => (LoopType::ForOfStatement, it.span, &it.body),
            AstKind::ContinueStatement(it) => {
                let label = it.label.as_ref().map(|label| label.name.as_str());
                let mut around = self.loops.iter_mut().rev();
                let target = around.find(|around| label.is_none() || around.label == label);
                if let Some(target) = target {
                    let mut segments = path.current_segments.iter().take(target.paths);
                    target.runs_again |= segments.any(|it| path.segments.is_reachable(*it));
                }
                return;
            }
            _ => return,
        };
        // Like ESLint, this only knows the label right before the loop
        let label = match parent(node.node_id(), self.ctx).kind() {
            AstKind::LabeledStatement(it) => Some(it.label.name.as_str()),
            _ => None,
        };
        self.loops.push(Loop {
            span,
            label,
            body: body.node_id(),
            // ESLint connects as many as the loop began with. Only `do` waits for its condition, and
            // merges all of them there.
            paths: if loop_type == LoopType::DoWhileStatement {
                usize::MAX
            } else {
                path.current_segments.len()
            },
            is_checked: path.is_reachable() && !self.ignore.contains(&loop_type),
            // ESLint leads from `b` back to `a` in `for (a of b)` when it enters the body. If that is
            // a `continue`, the rule takes this for the next round, whatever its label is.
            runs_again: matches!(loop_type, LoopType::ForInStatement | LoopType::ForOfStatement)
                && matches!(body, Statement::ContinueStatement(_)),
        });
    }

    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        if node.is_iteration_statement()
            && let Some(Loop { span, is_checked: true, runs_again: false, .. }) = self.loops.pop()
        {
            self.ctx.diagnostic(
                OxcDiagnostic::warn("Invalid loop. Its body allows only one iteration.")
                    .with_label(span),
            );
        }
        // ESLint cuts the path behind a jump only when it enters the next node
        let is_jump = matches!(
            node,
            AstKind::BreakStatement(_)
                | AstKind::ContinueStatement(_)
                | AstKind::ReturnStatement(_)
                | AstKind::ThrowStatement(_)
        );
        // A loop can be the body of the one around it
        if let Some(innermost) = self.loops.last_mut()
            && innermost.body == node.node_id()
            && !is_jump
        {
            // A function as the body has a path of its own here. Its end says nothing about the loop
            innermost.runs_again |= matches!(node, AstKind::Function(_)) || path.is_reachable();
        }
    }
}

impl Rule for NoUnreachableLoop {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        let config = DefaultRuleConfig::<NoUnreachableLoopConfig>::from_value(value)?.into_inner();
        Ok(Self(Box::new(config)))
    }

    fn run_once(&self, ctx: &LintContext) {
        let has_loop = ctx.nodes().contains_any(&AstTypesBitset::from_types(&[
            AstType::WhileStatement,
            AstType::DoWhileStatement,
            AstType::ForStatement,
            AstType::ForInStatement,
            AstType::ForOfStatement,
        ]));
        if has_loop {
            let mut checker = Checker { ctx, ignore: &self.0.ignore, loops: vec![] };
            ctx.code_paths().tell(&mut checker);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoUnreachableLoop>();
}
