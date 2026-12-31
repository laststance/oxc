use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{ClassType, FunctionType},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::eslint_tokens::is_parenthesised,
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Allow an assignment in parentheses.
    #[default]
    ExceptParens,
    /// Report every assignment.
    Always,
}

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
pub struct NoReturnAssign(Mode);

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows an assignment in a `return` statement or an arrow function body.
    ///
    /// ### Why is this bad?
    ///
    /// It is often a typo for a comparison, and hides a side effect.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// function doSomething() { return foo = bar + 2; }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// function doSomething() { return foo == bar + 2; }
    /// ```
    NoReturnAssign,
    eslint,
    style,
    tokens,
    config = Mode,
    version = "1.100.0",
    short_description = "Disallow assignment operators in `return` statements.",
);

/// Whether the walk from an assignment to its `return` or arrow stops here.
///
/// The original stops at every node type that ends with `Statement`, and at three expressions. The
/// body of a function is a `BlockStatement` there.
fn is_sentinel(kind: AstKind) -> bool {
    match kind {
        AstKind::ArrowFunctionExpression(_)
        | AstKind::BlockStatement(_)
        | AstKind::FunctionBody(_)
        | AstKind::BreakStatement(_)
        | AstKind::ContinueStatement(_)
        | AstKind::DebuggerStatement(_)
        | AstKind::DoWhileStatement(_)
        | AstKind::EmptyStatement(_)
        | AstKind::ExpressionStatement(_)
        | AstKind::ForInStatement(_)
        | AstKind::ForOfStatement(_)
        | AstKind::ForStatement(_)
        | AstKind::IfStatement(_)
        | AstKind::LabeledStatement(_)
        | AstKind::ReturnStatement(_)
        | AstKind::SwitchStatement(_)
        | AstKind::ThrowStatement(_)
        | AstKind::TryStatement(_)
        | AstKind::WhileStatement(_)
        | AstKind::WithStatement(_) => true,
        AstKind::Function(function) => function.r#type == FunctionType::FunctionExpression,
        AstKind::Class(class) => class.r#type == ClassType::ClassExpression,
        _ => false,
    }
}

fn report(message: &'static str, span: Span, ctx: &LintContext) {
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
}

impl Rule for NoReturnAssign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::AssignmentExpression(assignment) = node.kind() else { return };
        if self.0 == Mode::ExceptParens && is_parenthesised(&ctx.source_code(), assignment.span) {
            return;
        }
        let mut child = node;
        for around in ctx.nodes().ancestors(node.id()) {
            // ESTree has no parentheses
            if matches!(around.kind(), AstKind::ParenthesizedExpression(_)) {
                continue;
            }
            if !is_sentinel(around.kind()) {
                child = around;
                continue;
            }
            match around.kind() {
                AstKind::ReturnStatement(statement) => {
                    report("Return statement should not contain assignment.", statement.span, ctx);
                }
                AstKind::ArrowFunctionExpression(arrow) => {
                    let is_body = arrow
                        .body
                        .as_expression()
                        .is_some_and(|body| body.without_parentheses().span() == child.span());
                    if is_body {
                        report("Arrow function should not return assignment.", arrow.span, ctx);
                    }
                }
                _ => {}
            }
            return;
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoReturnAssign>();
}
