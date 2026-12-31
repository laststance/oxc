use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{
    AstKind,
    ast::{Argument, CallExpression, NewExpression},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        type_utils::{
            TypeOrValueSpecifier, is_error_like, is_promise_constructor_like, is_promise_like,
            is_readonly_error_like, is_type_any_type, is_type_unknown_type,
            type_matches_some_specifier,
        },
        typescript::{
            FunctionNode, argument_node, get_static_member_access_value_of, is_same_expression,
            skip_chain_expression, unparenthesized,
        },
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct PreferPromiseRejectErrors(Box<Config>);

#[derive(Debug, Default, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Types that a promise may reject with, although they are not errors.
    allow: Vec<TypeOrValueSpecifier>,
    /// Whether `Promise.reject()` without a value is fine.
    allow_empty_reject: bool,
    /// Whether a promise may reject with a value of type `any`.
    allow_throwing_any: bool,
    /// Whether a promise may reject with a value of type `unknown`.
    allow_throwing_unknown: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires an `Error` as the reason of a rejected promise.
    ///
    /// ### Why is this bad?
    ///
    /// Only an `Error` knows where it comes from, and code that catches it expects a `message`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// Promise.reject('Something went wrong');
    ///
    /// new Promise((resolve, reject) => reject(404));
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// Promise.reject(new Error('Something went wrong'));
    ///
    /// new Promise((resolve, reject) => reject(new Error('Not found')));
    /// ```
    PreferPromiseRejectErrors,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Require using Error objects as Promise rejection reasons.",
);

impl Rule for PreferPromiseRejectErrors {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        match node.kind() {
            AstKind::CallExpression(call) => {
                let callee = skip_chain_expression(&call.callee);
                let object = match callee {
                    AstKind::StaticMemberExpression(it) => &it.object,
                    AstKind::ComputedMemberExpression(it) => &it.object,
                    AstKind::PrivateFieldExpression(it) => &it.object,
                    _ => return,
                };
                if get_static_member_access_value_of(callee, ctx).as_deref() != Some("reject") {
                    return;
                }
                let types = ctx.types();
                let ty = types.type_of(object);
                let is_promise = {
                    let mut checker = types.checker();
                    is_promise_constructor_like(types.program, &mut checker, ty)
                        || is_promise_like(types.program, &mut checker, ty)
                };
                if is_promise {
                    self.check_reject(call, ctx);
                }
            }
            AstKind::NewExpression(it) => self.check_executor(it, ctx),
            _ => {}
        }
    }
}

impl PreferPromiseRejectErrors {
    fn check_reject<'a>(&self, call: &'a CallExpression<'a>, ctx: &LintContext<'a>) {
        let options = &self.0;
        let is_fine = match call.arguments.first() {
            None => options.allow_empty_reject,
            Some(argument) => {
                let types = ctx.types();
                let ty = types.type_at(argument_node(argument));
                type_matches_some_specifier(types, ty, &options.allow)
                    || options.allow_throwing_any && is_type_any_type(ty)
                    || options.allow_throwing_unknown && is_type_unknown_type(ty)
                    || is_error_like(types.program, &mut types.checker(), ty)
                    || is_readonly_error_like(types.program, &mut types.checker(), ty)
            }
        };
        if !is_fine {
            let message = "Expected the Promise rejection reason to be an Error.";
            ctx.diagnostic(OxcDiagnostic::warn(message).with_label(call.span));
        }
    }

    /// Checks the calls of `reject` in `new Promise((resolve, reject) => …)`.
    fn check_executor<'a>(&self, promise: &'a NewExpression<'a>, ctx: &LintContext<'a>) {
        let Some(function) = promise
            .arguments
            .first()
            .and_then(Argument::as_expression)
            .and_then(|executor| FunctionNode::from_expression(unparenthesized(executor)))
        else {
            return;
        };
        let types = ctx.types();
        let ty = types.type_at(skip_chain_expression(&promise.callee));
        if !is_promise_constructor_like(types.program, &mut types.checker(), ty) {
            return;
        }
        // `this` counts as the first parameter in ESTree
        let has_this = matches!(function, FunctionNode::Function(it) if it.this_param.is_some());
        let parameter = function.params().items.get(usize::from(!has_this));
        let Some(name) = parameter
            .filter(|parameter| parameter.initializer.is_none())
            .and_then(|parameter| parameter.pattern.get_binding_identifier())
        else {
            return;
        };
        let scopes = ctx.scope_manager();
        let variable = scopes
            .declared_variables(function.kind().node_id())
            .iter()
            .map(|variable| &scopes.variables[*variable])
            .find(|variable| {
                variable.identifiers.iter().any(|it| it.span.start == name.span.start)
            });
        let Some(variable) = variable else { return };
        for reference in &variable.references {
            let node = scopes.references[*reference].identifier.node;
            if let AstKind::CallExpression(call) = estree_nodes::parent(node, ctx).kind()
                && is_same_expression(&call.callee, node)
            {
                self.check_reject(call, ctx);
            }
        }
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<PreferPromiseRejectErrors>();
}
