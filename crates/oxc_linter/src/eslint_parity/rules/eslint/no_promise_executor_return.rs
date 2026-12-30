use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_parser::Kind;
use oxc_semantic::AstNode;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::{
    context::LintContext,
    eslint_parity::utils::{
        eslint_a::{is_global_reference, precedence_of},
        eslint_blocks::is_parenthesised,
        estree_nodes::{is_argument, is_function, parent},
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct NoPromiseExecutorReturn {
    /// Allow `return void value` and `() => void value`.
    allow_void: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows returning a value from the function that `new Promise` calls.
    ///
    /// ### Why is this bad?
    ///
    /// Nothing reads the value. `resolve` passes a result on.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// new Promise((resolve, reject) => { return result; });
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// new Promise((resolve, reject) => { resolve(result); });
    /// ```
    NoPromiseExecutorReturn,
    eslint,
    pedantic,
    tokens,
    suggestion,
    config = NoPromiseExecutorReturn,
    version = "1.100.0",
    short_description = "Disallow returning values from Promise executor functions.",
);

const MESSAGE: &str = "Return values from promise executor functions cannot be read.";

/// Whether the function is the first argument of the built-in `Promise`.
fn is_promise_executor(node: &AstNode, ctx: &LintContext) -> bool {
    let AstKind::NewExpression(expression) = parent(node.id(), ctx).kind() else { return false };
    let Expression::Identifier(callee) = expression.callee.without_parentheses() else {
        return false;
    };
    callee.name == "Promise"
        && expression.arguments.first().is_some_and(|first| is_argument(first, node.id()))
        && is_global_reference(ctx.scope_manager(), "Promise", callee.node_id())
}

fn is_void(expression: &Expression) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::Void
    )
}

/// Puts `void` in front of the expression behind `return` or `=>`.
///
/// @param `before` - `Kind::Return` or `Kind::Arrow`.
fn prepend_void(expression: &Expression, before: Kind, ctx: &LintContext) -> Option<RuleFix> {
    let value = expression.without_parentheses();
    let span = value.span();
    let source_code = ctx.source_code();
    let keyword = source_code.token_before_of(span.start, before)?;
    let first = source_code.token_after(keyword.end())?;
    let needs_parentheses = precedence_of(AstKind::from_expression(value)) < 16
        && !is_parenthesised(&source_code, span);
    let space = if before == Kind::Return && keyword.end() == first.start() { " " } else { "" };
    let range = Span::new(first.start(), span.end);
    let (open, close) = if needs_parentheses { ("(", ")") } else { ("", "") };
    let text = format!("{space}void {open}{}{close}", ctx.source_range(range));
    let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
    Some(fixer.replace(range, text).with_message("Prepend `void` to the expression."))
}

impl NoPromiseExecutorReturn {
    /// Reports the body of `() => value`.
    fn check_arrow(&self, node: &AstNode, ctx: &LintContext) {
        let AstKind::ArrowFunctionExpression(arrow) = node.kind() else { return };
        let Some(body) = arrow.body.as_expression() else { return };
        if !is_promise_executor(node, ctx) || (self.allow_void && is_void(body)) {
            return;
        }
        let value = body.without_parentheses();
        let diagnostic = OxcDiagnostic::warn(MESSAGE).with_label(value.span());
        let mut suggestions = Vec::new();
        if self.allow_void {
            suggestions.extend(prepend_void(body, Kind::Arrow, ctx));
        }
        // `{ function() {} }` and `{ class {} }` are syntax errors
        let needs_name = match value {
            Expression::FunctionExpression(function) => function.id.is_none(),
            Expression::ClassExpression(class) => class.id.is_none(),
            _ => false,
        };
        let source_code = ctx.source_code();
        if !needs_name
            && let Some(arrow_token) = source_code.token_before_of(value.span().start, Kind::Arrow)
            && let Some(first) = source_code.token_after(arrow_token.end())
        {
            let range = Span::new(first.start(), arrow.span.end);
            let fixer = RuleFixer::new(FixKind::Suggestion, ctx);
            let text = format!("{{{}}}", ctx.source_range(range));
            suggestions
                .push(fixer.replace(range, text).with_message("Wrap the expression in `{}`."));
        }
        ctx.diagnostic_with_suggestions(diagnostic, suggestions);
    }
}

impl Rule for NoPromiseExecutorReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ArrowFunctionExpression(_) => self.check_arrow(node, ctx),
            AstKind::ReturnStatement(statement) => {
                let Some(argument) = &statement.argument else { return };
                let function =
                    ctx.nodes().ancestors(node.id()).find(|around| is_function(around.kind()));
                if !function.is_some_and(|function| is_promise_executor(function, ctx))
                    || (self.allow_void && is_void(argument))
                {
                    return;
                }
                let diagnostic = OxcDiagnostic::warn(MESSAGE).with_label(statement.span);
                match prepend_void(argument, Kind::Return, ctx).filter(|_| self.allow_void) {
                    Some(suggestion) => {
                        ctx.diagnostic_with_suggestions(diagnostic, [suggestion]);
                    }
                    None => ctx.diagnostic(diagnostic),
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoPromiseExecutorReturn>();
}
