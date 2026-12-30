use oxc_ast::{
    AstKind,
    ast::{Argument, BinaryOperator, CallExpression, Expression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        eslint_b::{is_global_reference, member_property},
        eslint_react_dom_static_value::{Value, static_value},
        estree_nodes::{is_expression, parent},
        scope_manager::ScopeManager,
    },
    rule::Rule,
};

#[derive(Debug, Default, Clone)]
pub struct NoImpliedEval;

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows a string as the code of `setTimeout`, `setInterval` and `execScript`.
    ///
    /// ### Why is this bad?
    ///
    /// The string runs like `eval`, which is slow and opens the door to injected code.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// setTimeout("alert('Hi!');", 100);
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// setTimeout(function () { alert("Hi!"); }, 100);
    /// ```
    NoImpliedEval,
    eslint,
    suspicious,
    version = "1.100.0",
    short_description = "Disallow the use of `eval()`-like methods.",
);

fn is_eval_like(name: &str) -> bool {
    matches!(name, "setInterval" | "setTimeout" | "execScript")
}

/// Whether the expression is a string or template, also as a part of a `+`.
fn is_evaluated_string(expression: &Expression) -> bool {
    match expression.without_parentheses() {
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => true,
        Expression::BinaryExpression(binary) => {
            binary.operator == BinaryOperator::Addition
                && (is_evaluated_string(&binary.left) || is_evaluated_string(&binary.right))
        }
        _ => false,
    }
}

/// Reports the call if its first argument is a string.
///
/// @param name - Name of the function that runs the string.
fn check_call<'a>(call: &'a CallExpression<'a>, name: &str, ctx: &LintContext<'a>) {
    let Some(first) = call.arguments.first().and_then(Argument::as_expression) else { return };
    let is_string =
        is_evaluated_string(first) || matches!(static_value(first, ctx), Some(Value::String(_)));
    if !is_string {
        return;
    }
    let message = if name == "execScript" {
        "Implied eval. Do not use execScript()."
    } else {
        "Implied eval. Consider passing a function instead of a string."
    };
    ctx.diagnostic(OxcDiagnostic::warn(message).with_label(call.span));
}

/// Reports `window.setTimeout("code")` and its kin.
fn check_global_object(ctx: &LintContext) {
    let scopes = ctx.scope_manager();
    for name in ["global", "window", "globalThis", "self"] {
        let Some(variable) = scopes.variable_in(ScopeManager::GLOBAL, name) else { continue };
        let variable = &scopes.variables[variable];
        if !variable.defs.is_empty() {
            continue;
        }
        for reference in &variable.references {
            let mut node = parent(scopes.references[*reference].identifier.node, ctx);
            // `window.window.setTimeout`
            while member_property(node, ctx).is_some_and(|(property, _)| property == name) {
                node = parent(node.id(), ctx);
            }
            let Some((property, _)) = member_property(node, ctx) else { continue };
            if !is_eval_like(&property) {
                continue;
            }
            let mut callee = node;
            let around = parent(node.id(), ctx);
            if matches!(around.kind(), AstKind::ChainExpression(_)) {
                callee = around;
            }
            if let AstKind::CallExpression(call) = parent(callee.id(), ctx).kind()
                && is_expression(&call.callee, callee.id())
            {
                check_call(call, &property, ctx);
            }
        }
    }
}

impl Rule for NoImpliedEval {
    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::CallExpression(call) = node.kind() else { return };
        let Expression::Identifier(callee) = call.callee.without_parentheses() else { return };
        if is_eval_like(&callee.name) && is_global_reference(callee, ctx) {
            check_call(call, &callee.name, ctx);
        }
    }

    fn run_once(&self, ctx: &LintContext) {
        let text = ctx.source_text();
        let has = |words: &[&str]| words.iter().any(|word| text.contains(word));
        // Both names have to appear, and an escape can spell either
        if has(&["window", "global", "self", "\\u"])
            && has(&["setTimeout", "setInterval", "execScript", "\\"])
        {
            check_global_object(ctx);
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<NoImpliedEval>();
}
