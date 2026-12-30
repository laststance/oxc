use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_blocks::is_parenthesised,
        estree_nodes::{is_expression, is_function, parent},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoCondAssign(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
enum Mode {
    /// Allow an assignment in a test if it has its own parentheses.
    #[default]
    ExceptParens,
    /// Disallow every assignment in a test.
    Always,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows assignments in the test of `if`, `for`, `while`, `do...while` and `?:`.
    ///
    /// ### Why is this bad?
    ///
    /// `if (x = 0)` is most often a mistyped `if (x === 0)`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (x = 0) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (x === 0) {}
    /// while ((node = node.parent)) {}
    /// ```
    NoCondAssign,
    eslint,
    correctness,
    tokens,
    config = Mode,
    version = "1.100.0",
    short_description = "Disallow assignment operators in conditional expressions.",
);

/// The test of a conditional statement or expression.
fn test_of(kind: AstKind<'_>) -> Option<&Expression<'_>> {
    match kind {
        AstKind::IfStatement(statement) => Some(&statement.test),
        AstKind::WhileStatement(statement) => Some(&statement.test),
        AstKind::DoWhileStatement(statement) => Some(&statement.test),
        AstKind::ForStatement(statement) => statement.test.as_ref(),
        AstKind::ConditionalExpression(expression) => Some(&expression.test),
        _ => None,
    }
}

/// How the message names the statement around the assignment.
fn describe(kind: AstKind) -> &'static str {
    match kind {
        AstKind::IfStatement(_) => "an 'if' statement",
        AstKind::WhileStatement(_) => "a 'while' statement",
        AstKind::DoWhileStatement(_) => "a 'do...while' statement",
        AstKind::ForStatement(_) => "a 'for' statement",
        _ => "ConditionalExpression",
    }
}

/// Whether two pairs of parentheses are around the node.
fn is_parenthesised_twice(span: Span, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    is_parenthesised(&source_code, span)
        && source_code
            .token_before(span.start)
            .and_then(|token| source_code.token_before(token.start()))
            .is_some_and(|token| source_code.value(token) == "(")
        && source_code
            .token_after(span.end)
            .and_then(|token| source_code.token_after(token.end()))
            .is_some_and(|token| source_code.value(token) == ")")
}

/// Reports an assignment that lies anywhere inside a test, up to the closest function.
fn check_ancestors(node: &AstNode, ctx: &LintContext) {
    let mut current = node.id();
    while current != NodeId::ROOT {
        let around = parent(current, ctx);
        let kind = around.kind();
        if test_of(kind).is_some_and(|test| is_expression(test, current)) {
            ctx.diagnostic(
                OxcDiagnostic::warn(format!("Unexpected assignment within {}.", describe(kind)))
                    .with_label(node.span()),
            );
            return;
        }
        if is_function(kind) {
            return;
        }
        current = around.id();
    }
}

impl Rule for NoCondAssign {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Mode>>(value).map(|mode| Self(mode.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        if self.0 == Mode::Always {
            if matches!(node.kind(), AstKind::AssignmentExpression(_)) {
                check_ancestors(node, ctx);
            }
            return;
        }
        let Some(test) = test_of(node.kind()) else { return };
        let Expression::AssignmentExpression(assignment) = test.without_parentheses() else {
            return;
        };
        // The parentheses of a `for` statement are not around its test
        let is_wrapped = if matches!(node.kind(), AstKind::ForStatement(_)) {
            is_parenthesised(&ctx.source_code(), assignment.span)
        } else {
            is_parenthesised_twice(assignment.span, ctx)
        };
        if !is_wrapped {
            ctx.diagnostic(
                OxcDiagnostic::warn(
                    "Expected a conditional expression and instead saw an assignment.",
                )
                .with_label(assignment.span),
            );
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoCondAssign>();
}
