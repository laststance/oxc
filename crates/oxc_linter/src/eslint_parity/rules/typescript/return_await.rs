use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;
use oxc_span::GetSpan;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::typescript::{
        Awaitable, FunctionNode, OperatorPrecedence, get_await_token_removal_range,
        get_operator_precedence_for_node, get_parent_function_node,
        is_start_of_arrow_function_body_needing_parentheses, needs_to_be_awaited, unparenthesized,
    },
    fixer::{RuleFix, RuleFixer},
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct ReturnAwait(Mode);

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    /// Every returned promise needs `await`.
    Always,
    /// A returned promise needs `await` where the function handles errors. Elsewhere both are fine.
    ErrorHandlingCorrectnessOnly,
    /// A returned promise needs `await` where the function handles errors, and nowhere else.
    #[default]
    InTryCatch,
    /// No returned promise may have `await`.
    Never,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Decides whether `await` has to stand before a promise that an async function returns.
    ///
    /// ### Why is this bad?
    ///
    /// Without `await` in a `try` block, the function returns before the promise rejects, and `catch`
    /// never runs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// async function load() {
    ///   try {
    ///     return fetch('/data');
    ///   } catch {
    ///     return null;
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// async function load() {
    ///   try {
    ///     return await fetch('/data');
    ///   } catch {
    ///     return null;
    ///   }
    /// }
    /// ```
    ReturnAwait,
    typescript,
    pedantic,
    fix_suggestion,
    tokens,
    types,
    config = Mode,
    version = "1.100.0",
    short_description = "Enforce consistent awaiting of returned promises.",
);

impl Rule for ReturnAwait {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::ArrowFunctionExpression(it) if it.r#async => {
                if let Some(body) = it.body.as_expression() {
                    self.check(body, ctx);
                }
            }
            AstKind::ReturnStatement(it) => {
                let Some(argument) = &it.argument else { return };
                if get_parent_function_node(node.id(), ctx).is_some_and(FunctionNode::is_async) {
                    self.check(argument, ctx);
                }
            }
            _ => {}
        }
    }
}

impl ReturnAwait {
    /// Checks each value that the expression can give.
    fn check<'a>(&self, expression: &'a Expression<'a>, ctx: &LintContext<'a>) {
        let expression = unparenthesized(expression);
        if let Expression::ConditionalExpression(it) = expression {
            self.check(&it.alternate, ctx);
            self.check(&it.consequent, ctx);
            return;
        }
        let types = ctx.types();
        let awaited = match expression {
            Expression::AwaitExpression(it) => Some(&it.argument),
            _ => None,
        };
        let ty = types.type_of(awaited.unwrap_or(expression));
        let awaitable =
            needs_to_be_awaited(&mut types.checker(), types.ts_expression(expression), ty);
        let report =
            |message: &'static str| OxcDiagnostic::warn(message).with_label(expression.span());
        if awaitable != Awaitable::Always {
            if awaited.is_some() && awaitable == Awaitable::Never {
                let diagnostic =
                    report("Returning an awaited value that is not a promise is not allowed.");
                ctx.diagnostic_with_fix(diagnostic, |fixer| remove_await(expression, fixer, ctx));
            }
            return;
        }

        let node = AstKind::from_expression(expression).node_id();
        let handles_errors = is_in_error_handling(node, ctx) || is_after_resource(node, ctx);
        let needs_await = match self.0 {
            Mode::Always => true,
            Mode::ErrorHandlingCorrectnessOnly if !handles_errors => return,
            Mode::ErrorHandlingCorrectnessOnly | Mode::InTryCatch => handles_errors,
            Mode::Never => false,
        };
        if needs_await == awaited.is_some() {
            return;
        }
        let (diagnostic, suggestion) = if needs_await {
            (
                report("Returning an awaited promise is required in this context."),
                "Add `await` before the expression. Use caution as this may impact control flow.",
            )
        } else {
            (
                report("Returning an awaited promise is not allowed in this context."),
                "Remove `await` before the expression. Use caution as this may impact control flow.",
            )
        };
        let change = |fixer: RuleFixer<'_, 'a>| {
            let fix = if needs_await {
                insert_await(expression, fixer)
            } else {
                remove_await(expression, fixer, ctx)
            };
            fix.with_message(suggestion)
        };
        // Where the function handles errors, the change can lead to other code that runs
        if handles_errors {
            ctx.diagnostic_with_suggestion(diagnostic, change);
        } else {
            ctx.diagnostic_with_fix(diagnostic, change);
        }
    }
}

/// Whether other code of the function runs if the promise rejects at this place.
fn is_in_error_handling(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let mut child = node;
    for ancestor in ctx.nodes().ancestors(node) {
        match ancestor.kind() {
            AstKind::Function(_) | AstKind::ArrowFunctionExpression(_) => return false,
            AstKind::TryStatement(it) => {
                if it.block.node_id.get() == child {
                    return true;
                }
                // After `catch`, only `finally` still runs
                let is_in_handler =
                    it.handler.as_ref().is_some_and(|handler| handler.node_id.get() == child);
                if is_in_handler && it.finalizer.is_some() {
                    return true;
                }
            }
            _ => {}
        }
        child = ancestor.id();
    }
    false
}

/// Whether a `using` before this place cleans up when the function returns.
fn is_after_resource(node: NodeId, ctx: &LintContext<'_>) -> bool {
    let start = ctx.nodes().kind(node).span().start;
    let scopes = ctx.scope_manager();
    let mut index = scopes.scope_of(node, ctx);
    let function_scope = scopes.scopes[index].variable_scope;
    loop {
        let scope = &scopes.scopes[index];
        let has_resource = scope.variables.iter().any(|variable| {
            let [definition] = scopes.variables[*variable].defs.as_slice() else { return false };
            let declaration = ctx.nodes().parent_kind(definition.node);
            matches!(declaration, AstKind::VariableDeclaration(it) if it.kind.is_using())
                && ctx.nodes().kind(definition.node).span().end < start
        });
        if has_resource {
            return true;
        }
        match scope.upper {
            Some(upper) if index != function_scope => index = upper,
            _ => return false,
        }
    }
}

fn insert_await<'a>(expression: &'a Expression<'a>, fixer: RuleFixer<'_, 'a>) -> RuleFix {
    let span = expression.span();
    let precedence = get_operator_precedence_for_node(AstKind::from_expression(expression));
    if precedence > OperatorPrecedence::Unary {
        return fixer.insert_text_before_range(span, "await ");
    }
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(2);
    fix.push(fixer.insert_text_before_range(span, "await ("));
    fix.push(fixer.insert_text_after_range(span, ")"));
    fix
}

fn remove_await<'a>(
    expression: &'a Expression<'a>,
    fixer: RuleFixer<'_, 'a>,
    ctx: &LintContext<'a>,
) -> RuleFix {
    let source = ctx.source_code();
    let Expression::AwaitExpression(it) = expression else { return fixer.noop() };
    let Some(keyword) = source.first_token(it.span) else { return fixer.noop() };
    let removed = get_await_token_removal_range(&source, keyword);
    let needs_parentheses = source.token_after(keyword.end()).is_some_and(|operand| {
        is_start_of_arrow_function_body_needing_parentheses(it.node_id.get(), operand, ctx)
    });
    if !needs_parentheses {
        return fixer.delete_range(removed).with_message("Remove `await`.");
    }
    let argument = unparenthesized(&it.argument).span();
    let fixer = fixer.for_multifix();
    let mut fix = fixer.new_fix_with_capacity(3);
    fix.push(fixer.delete_range(removed));
    fix.push(fixer.insert_text_before_range(argument, "("));
    fix.push(fixer.insert_text_after_range(argument, ")"));
    fix.with_message("Remove `await`.")
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<ReturnAwait>();
}
