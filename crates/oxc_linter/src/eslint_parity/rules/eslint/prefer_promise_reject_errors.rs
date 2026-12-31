use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{Argument, BindingPattern, CallExpression, Expression, FormalParameters},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_semantic::NodeId;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::could_be_error,
        eslint_a::{is_global_reference, skip_chain_to_member, static_member_name},
        estree_nodes::{is_expression, parent},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferPromiseRejectErrors(Config);

#[derive(Debug, Default, Clone, Copy, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Accept `reject()` without a reason.
    allow_empty_reject: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an `Error` object as the reason of a rejected promise.
    ///
    /// ### Why is this bad?
    ///
    /// Only an `Error` object records where it was made, which the code that handles the rejection
    /// needs.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// Promise.reject("something bad happened");
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// Promise.reject(new Error("something bad happened"));
    /// ```
    PreferPromiseRejectErrors,
    eslint,
    pedantic,
    config = Config,
    version = "1.100.0",
    short_description = "Require using `Error` objects as Promise rejection reasons.",
);

/// The name of the second parameter of the function, if it is a plain name.
///
/// ESTree counts a TypeScript `this` parameter as one.
fn second_parameter<'a>(params: &FormalParameters<'a>, has_this: bool) -> Option<&'a str> {
    let parameter = params.items.get(usize::from(!has_this))?;
    // A property of a class is another node type
    if parameter.initializer.is_some()
        || parameter.accessibility.is_some()
        || parameter.readonly
        || parameter.r#override
    {
        return None;
    }
    match &parameter.pattern {
        BindingPattern::BindingIdentifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

impl PreferPromiseRejectErrors {
    /// Reports a call that rejects with something that is no error.
    fn check_reject<'a>(&self, call: &CallExpression<'a>, ctx: &LintContext<'a>) {
        if call.arguments.is_empty() && self.0.allow_empty_reject {
            return;
        }
        let is_error =
            call.arguments.first().and_then(Argument::as_expression).is_some_and(|reason| {
                could_be_error(reason)
                    && !matches!(
                        reason.without_parentheses(),
                        Expression::Identifier(id) if id.name == "undefined"
                            && is_global_reference(ctx.scope_manager(), "undefined", id.node_id())
                    )
            });
        if !is_error {
            ctx.diagnostic(
                OxcDiagnostic::warn("Expected the Promise rejection reason to be an Error.")
                    .with_label(call.span),
            );
        }
    }

    /// Checks the calls of the `reject` parameter of `new Promise((resolve, reject) => {})`.
    fn check_executor<'a>(&self, executor: &Expression<'a>, ctx: &LintContext<'a>) {
        let (name, node): (Option<&str>, NodeId) = match executor.without_parentheses() {
            Expression::ArrowFunctionExpression(arrow) => {
                (second_parameter(&arrow.params, false), arrow.node_id())
            }
            Expression::FunctionExpression(function) => (
                second_parameter(&function.params, function.this_param.is_some()),
                function.node_id(),
            ),
            _ => return,
        };
        let Some(name) = name else { return };
        let scopes = ctx.scope_manager();
        let Some(variable) = scopes
            .declared_variables(node)
            .iter()
            .find(|variable| scopes.variables[**variable].name == name)
        else {
            return;
        };
        for reference in &scopes.variables[*variable].references {
            let reference = &scopes.references[*reference];
            if !reference.is_read {
                continue;
            }
            let id = reference.identifier.node;
            if let AstKind::CallExpression(call) = parent(id, ctx).kind()
                && is_expression(&call.callee, id)
            {
                self.check_reject(call, ctx);
            }
        }
    }
}

/// Whether the expression is the global `Promise`.
fn is_promise(expression: &Expression, ctx: &LintContext) -> bool {
    matches!(
        expression.without_parentheses(),
        Expression::Identifier(id) if id.name == "Promise"
            && is_global_reference(ctx.scope_manager(), "Promise", id.node_id())
    )
}

impl Rule for PreferPromiseRejectErrors {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                if let Some(member) = skip_chain_to_member(&call.callee)
                    && static_member_name(member).is_some_and(|name| name == "reject")
                    && is_promise(member.object(), ctx)
                {
                    self.check_reject(call, ctx);
                }
            }
            AstKind::NewExpression(new) if is_promise(&new.callee, ctx) => {
                if let Some(executor) = new.arguments.first().and_then(Argument::as_expression) {
                    self.check_executor(executor, ctx);
                }
            }
            _ => {}
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferPromiseRejectErrors>();
}
