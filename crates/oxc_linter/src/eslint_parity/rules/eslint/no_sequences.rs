use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::{
        SourceCode,
        utils::{eslint_blocks::is_parenthesised, estree_nodes::parent},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoSequences {
    /// Whether extra parentheses allow a sequence.
    allow_in_parentheses: bool,
}

impl Default for NoSequences {
    fn default() -> Self {
        Self { allow_in_parentheses: true }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows the comma operator.
    ///
    /// ### Why is this bad?
    ///
    /// It hides side effects, and is often a typo for `;`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// foo = doSomething(), val;
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// foo = (doSomething(), val);
    /// ```
    NoSequences,
    eslint,
    restriction,
    tokens,
    config = NoSequences,
    version = "1.100.0",
    short_description = "Disallow comma operators.",
);

/// Whether the parent has parentheses of its own around this expression, so that one pair more is
/// needed to show intent.
fn requires_extra_parentheses(node: &AstNode, ctx: &LintContext) -> bool {
    let is_node = |expression: &Expression| expression.without_parentheses().node_id() == node.id();
    match parent(node.id(), ctx).kind() {
        AstKind::DoWhileStatement(statement) => is_node(&statement.test),
        AstKind::IfStatement(statement) => is_node(&statement.test),
        AstKind::SwitchStatement(statement) => is_node(&statement.discriminant),
        AstKind::WhileStatement(statement) => is_node(&statement.test),
        AstKind::WithStatement(statement) => is_node(&statement.object),
        AstKind::ArrowFunctionExpression(arrow) => arrow.body.as_expression().is_some_and(is_node),
        _ => false,
    }
}

/// Whether two pairs of parentheses are around the span.
fn is_parenthesised_twice(source_code: &SourceCode, span: Span) -> bool {
    if !is_parenthesised(source_code, span) {
        return false;
    }
    let outer = |token: Option<&oxc_parser::Token>, kind| token.is_some_and(|it| it.kind() == kind);
    let before = source_code
        .token_before(span.start)
        .and_then(|first| source_code.token_before(first.start()));
    let after =
        source_code.token_after(span.end).and_then(|first| source_code.token_after(first.end()));
    outer(before, Kind::LParen) && outer(after, Kind::RParen)
}

impl Rule for NoSequences {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::SequenceExpression(sequence) = node.kind() else { return };
        // A `for` has no other way to do two things
        if let AstKind::ForStatement(statement) = parent(node.id(), ctx).kind() {
            let span = sequence.span;
            let is_part = |part: Option<Span>| part == Some(span);
            if is_part(statement.update.as_ref().map(|it| it.without_parentheses().span()))
                || is_part(
                    statement
                        .init
                        .as_ref()
                        .and_then(|it| it.as_expression())
                        .map(|it| it.without_parentheses().span()),
                )
            {
                return;
            }
        }
        let source_code = ctx.source_code();
        if self.allow_in_parentheses {
            let is_allowed = if requires_extra_parentheses(node, ctx) {
                is_parenthesised_twice(&source_code, sequence.span)
            } else {
                is_parenthesised(&source_code, sequence.span)
            };
            if is_allowed {
                return;
            }
        }
        let Some(first) = sequence.expressions.first() else { return };
        let Some(comma) = source_code.token_after_of(first.span().end, Kind::Comma) else { return };
        ctx.diagnostic(
            OxcDiagnostic::warn("Unexpected use of comma operator.").with_label(comma.span()),
        );
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoSequences>();
}
