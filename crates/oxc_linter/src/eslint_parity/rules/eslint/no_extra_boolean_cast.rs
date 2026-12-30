use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_b::is_global_reference,
        eslint_blocks::{can_tokens_be_adjacent, is_parenthesised},
        estree_nodes::parent,
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct NoExtraBooleanCast(NoExtraBooleanCastConfig);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoExtraBooleanCastConfig {
    /// Also look through `||`, `&&`, `??`, `?:` and `,`.
    enforce_for_inner_expressions: bool,
    /// Also look through `||` and `&&`. Deprecated in ESLint.
    enforce_for_logical_operands: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `!!` and `Boolean()` where the value becomes a boolean anyway.
    ///
    /// ### Why is this bad?
    ///
    /// A test such as `if (x)` already converts `x`, so the cast adds nothing.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// if (!!foo) {}
    /// if (Boolean(foo)) {}
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// if (foo) {}
    /// var bar = !!foo;
    /// ```
    NoExtraBooleanCast,
    eslint,
    correctness,
    tokens,
    fix,
    config = NoExtraBooleanCastConfig,
    version = "1.100.0",
    short_description = "Disallow unnecessary boolean casts.",
);

/// `Boolean` that means the built-in, as the callee of a call or of `new`.
fn is_boolean(callee: &Expression, ctx: &LintContext) -> bool {
    matches!(
        callee.without_parentheses(),
        Expression::Identifier(id) if id.name == "Boolean" && is_global_reference(id, ctx)
    )
}

/// Whether `child` is the first argument of `Boolean()` or `new Boolean()`.
fn is_boolean_argument(node: AstKind, child: Span, ctx: &LintContext) -> bool {
    let (callee, arguments) = match node {
        AstKind::CallExpression(call) => (&call.callee, &call.arguments),
        AstKind::NewExpression(call) => (&call.callee, &call.arguments),
        _ => return false,
    };
    arguments
        .first()
        .and_then(Argument::as_expression)
        .is_some_and(|first| first.without_parentheses().span() == child)
        && is_boolean(callee, ctx)
}

/// The test of a statement or a `?:`, which converts its value to a boolean.
fn test_of(node: AstKind<'_>) -> Option<&Expression<'_>> {
    match node {
        AstKind::IfStatement(statement) => Some(&statement.test),
        AstKind::DoWhileStatement(statement) => Some(&statement.test),
        AstKind::WhileStatement(statement) => Some(&statement.test),
        AstKind::ConditionalExpression(expression) => Some(&expression.test),
        AstKind::ForStatement(statement) => statement.test.as_ref(),
        _ => None,
    }
}

impl NoExtraBooleanCast {
    /// Whether the value of the node becomes a boolean, maybe after passing through more operators.
    fn is_in_flagged_context(&self, node: &AstNode, ctx: &LintContext) -> bool {
        let around = parent(node.id(), ctx);
        let span = node.span();
        let is_node = |expression: &Expression| expression.without_parentheses().span() == span;
        let config = self.0;
        let passes_value_on = match around.kind() {
            AstKind::ChainExpression(_) => true,
            AstKind::LogicalExpression(logical) => match logical.operator {
                LogicalOperator::Or | LogicalOperator::And => {
                    config.enforce_for_logical_operands || config.enforce_for_inner_expressions
                }
                LogicalOperator::Coalesce => {
                    config.enforce_for_inner_expressions && is_node(&logical.right)
                }
            },
            AstKind::ConditionalExpression(conditional) => {
                config.enforce_for_inner_expressions
                    && (is_node(&conditional.consequent) || is_node(&conditional.alternate))
            }
            AstKind::SequenceExpression(sequence) => {
                config.enforce_for_inner_expressions
                    && sequence.expressions.last().is_some_and(is_node)
            }
            _ => false,
        };
        if passes_value_on {
            return self.is_in_flagged_context(around, ctx);
        }
        // The value becomes a boolean right here
        is_boolean_argument(around.kind(), span, ctx)
            || test_of(around.kind()).is_some_and(is_node)
            || matches!(
                around.kind(),
                AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot
            )
    }
}

/// `astUtils.getPrecedence`.
fn precedence(expression: &Expression) -> i32 {
    match expression.without_parentheses() {
        Expression::SequenceExpression(_) => 0,
        Expression::AssignmentExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::YieldExpression(_) => 1,
        Expression::ConditionalExpression(_) => 3,
        Expression::LogicalExpression(logical) => match logical.operator {
            LogicalOperator::Or | LogicalOperator::Coalesce => 4,
            LogicalOperator::And => 5,
        },
        Expression::BinaryExpression(binary) => binary_precedence(binary.operator),
        Expression::PrivateInExpression(_) => 10,
        Expression::UnaryExpression(_) | Expression::AwaitExpression(_) => 16,
        Expression::UpdateExpression(_) => 17,
        Expression::CallExpression(_)
        | Expression::ChainExpression(_)
        | Expression::ImportExpression(_) => 18,
        Expression::NewExpression(_) => 19,
        // ESLint's list of node types has no TypeScript, so those count as the loosest
        Expression::TSAsExpression(_)
        | Expression::TSSatisfiesExpression(_)
        | Expression::TSTypeAssertion(_)
        | Expression::TSNonNullExpression(_)
        | Expression::TSInstantiationExpression(_) => -1,
        _ => 20,
    }
}

fn binary_precedence(operator: BinaryOperator) -> i32 {
    match operator.as_str() {
        "|" => 6,
        "^" => 7,
        "&" => 8,
        "==" | "!=" | "===" | "!==" => 9,
        "<" | "<=" | ">" | ">=" | "in" | "instanceof" => 10,
        "<<" | ">>" | ">>>" => 11,
        "+" | "-" => 12,
        "*" | "/" | "%" => 13,
        _ => 15,
    }
}

/// `??` cannot stand next to `||` or `&&` without parentheses.
fn mixes_with_coalesce(expression: &Expression, around: LogicalOperator) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::LogicalExpression(logical)
            if (logical.operator == LogicalOperator::Coalesce)
                != (around == LogicalOperator::Coalesce)
    )
}

/// Whether `replacement` needs parentheses where `previous` stands.
fn needs_parentheses(previous: &AstNode, replacement: &Expression, ctx: &LintContext) -> bool {
    let around = parent(previous.id(), ctx);
    if matches!(around.kind(), AstKind::ChainExpression(_)) {
        return needs_parentheses(around, replacement, ctx);
    }
    let span = previous.span();
    if has_own_parentheses(previous, ctx) {
        return false;
    }
    let is_previous = |expression: &Expression| expression.without_parentheses().span() == span;
    match around.kind() {
        AstKind::CallExpression(_) | AstKind::NewExpression(_) => {
            matches!(replacement.without_parentheses(), Expression::SequenceExpression(_))
        }
        AstKind::ConditionalExpression(conditional) => {
            if is_previous(&conditional.test) {
                precedence(replacement) <= 3
            } else {
                precedence(replacement) < 1
            }
        }
        AstKind::UnaryExpression(_) => precedence(replacement) < 16,
        AstKind::LogicalExpression(logical) => {
            let around = match logical.operator {
                LogicalOperator::Or | LogicalOperator::Coalesce => 4,
                LogicalOperator::And => 5,
            };
            mixes_with_coalesce(replacement, logical.operator)
                || if is_previous(&logical.left) {
                    precedence(replacement) < around
                } else {
                    precedence(replacement) <= around
                }
        }
        _ => false,
    }
}

/// Parentheses around the node that are not part of the syntax around it, such as `if (...)`.
fn has_own_parentheses(node: &AstNode, ctx: &LintContext) -> bool {
    let source_code = ctx.source_code();
    let span = node.span();
    if !is_parenthesised(&source_code, span) {
        return false;
    }
    let around = parent(node.id(), ctx);
    let is_node = |expression: &Expression| expression.without_parentheses().span() == span;
    // The `(` of the syntax, which does not count
    let syntax = match around.kind() {
        AstKind::CallExpression(call) if is_only_argument(&call.arguments, span) => {
            let end = call.type_arguments.as_ref().map_or(call.callee.span().end, |a| a.span.end);
            source_code.token_after_of(end, Kind::LParen)
        }
        AstKind::NewExpression(call) if is_only_argument(&call.arguments, span) => {
            let end = call.type_arguments.as_ref().map_or(call.callee.span().end, |a| a.span.end);
            source_code.token_after_of(end, Kind::LParen)
        }
        AstKind::DoWhileStatement(statement) if is_node(&statement.test) => {
            source_code.token_after_of(statement.body.span().end, Kind::LParen)
        }
        AstKind::IfStatement(statement) if is_node(&statement.test) => {
            source_code.tokens_in(statement.span).get(1)
        }
        AstKind::WhileStatement(statement) if is_node(&statement.test) => {
            source_code.tokens_in(statement.span).get(1)
        }
        _ => None,
    };
    let before = source_code.token_before(span.start);
    syntax.is_none_or(|syntax| before.is_some_and(|before| before.start() != syntax.start()))
}

fn is_only_argument(arguments: &[Argument], node: Span) -> bool {
    matches!(
        arguments,
        [argument] if argument.as_expression().is_some_and(|a| a.without_parentheses().span() == node)
    )
}

/// `replacement` with a space in front if it would join the token before `span`.
fn set_apart(
    span: Span,
    replacement: &str,
    first: Kind,
    first_value: &str,
    ctx: &LintContext,
) -> String {
    let source_code = ctx.source_code();
    let joins = source_code.token_before(span.start).is_some_and(|before| {
        before.end() == span.start
            && !can_tokens_be_adjacent(
                before.kind(),
                source_code.value(before),
                Some(first),
                first_value,
            )
    });
    if joins { format!(" {replacement}") } else { replacement.to_string() }
}

fn has_comments_in(span: Span, ctx: &LintContext) -> bool {
    ctx.source_code().comments_exist_between(span.start, span.end)
}

/// Drops the `!!` in front of `argument`.
fn negation_fix(
    outer: &AstNode,
    argument: &Expression,
    ctx: &LintContext,
) -> Option<(Span, String)> {
    let span = outer.span();
    if has_comments_in(span, ctx) {
        return None;
    }
    let argument_span = argument.without_parentheses().span();
    let text = ctx.source_range(argument_span);
    if needs_parentheses(outer, argument, ctx) {
        return Some((span, format!("({text})")));
    }
    let source_code = ctx.source_code();
    let first = source_code.first_token(argument_span)?;
    Some((span, set_apart(span, text, first.kind(), source_code.value(first), ctx)))
}

/// Replaces `Boolean(x)` with `x`, or `Boolean()` with a literal.
fn call_fix(node: &AstNode, call: &CallExpression, ctx: &LintContext) -> Option<(Span, String)> {
    match call.arguments.as_slice() {
        [] => {
            let around = parent(node.id(), ctx);
            if matches!(around.kind(), AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot)
            {
                let span = around.span();
                (!has_comments_in(span, ctx))
                    .then(|| (span, set_apart(span, "true", Kind::True, "true", ctx)))
            } else {
                (!has_comments_in(call.span, ctx)).then(|| (call.span, "false".to_string()))
            }
        }
        [argument] => {
            let argument = argument.as_expression()?;
            if has_comments_in(call.span, ctx) {
                return None;
            }
            let text = ctx.source_range(argument.without_parentheses().span());
            let text = if needs_parentheses(node, argument, ctx) {
                format!("({text})")
            } else {
                text.to_string()
            };
            Some((call.span, text))
        }
        _ => None,
    }
}

fn report(message: &'static str, span: Span, fix: Option<(Span, String)>, ctx: &LintContext) {
    let diagnostic = OxcDiagnostic::warn(message).with_label(span);
    match fix {
        Some((range, text)) => {
            ctx.diagnostic_with_fix(diagnostic, |fixer| fixer.replace(range, text));
        }
        None => ctx.diagnostic(diagnostic),
    }
}

impl Rule for NoExtraBooleanCast {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<NoExtraBooleanCastConfig>>(value)
            .map(|config| Self(config.into_inner()))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::UnaryExpression(inner) if inner.operator == UnaryOperator::LogicalNot => {
                let outer = parent(node.id(), ctx);
                if !matches!(outer.kind(), AstKind::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot)
                    || !self.is_in_flagged_context(outer, ctx)
                {
                    return;
                }
                let fix = negation_fix(outer, &inner.argument, ctx);
                report("Redundant double negation.", outer.span(), fix, ctx);
            }
            AstKind::CallExpression(call)
                if is_boolean(&call.callee, ctx) && self.is_in_flagged_context(node, ctx) =>
            {
                let fix = call_fix(node, call, ctx);
                report("Redundant Boolean call.", call.span, fix, ctx);
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoExtraBooleanCast>();
}
