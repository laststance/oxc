use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use oxc_ast::{AstKind, ast::Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;
use oxc_span::GetSpan;
use oxc_type_aware::checker::TypeFlags;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        estree_nodes,
        scope_manager::DefinitionKind,
        ts_api_utils::{is_thenable_type, is_type_flag_set},
        type_utils::{
            TypeOrValueSpecifier, is_error_like, is_type_any_type, is_type_unknown_type,
            type_matches_some_specifier,
        },
        typescript::{is_same_expression, parse_promise_call, unparenthesized},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone, Deserialize)]
pub struct OnlyThrowError(Box<Config>);

#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct Config {
    /// Types that code may throw, although they are not errors.
    allow: Vec<TypeOrValueSpecifier>,
    /// Whether code may throw a value again that it caught.
    allow_rethrowing: bool,
    /// Whether code may throw values of type `any`.
    allow_throwing_any: bool,
    /// Whether code may throw values of type `unknown`.
    allow_throwing_unknown: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            allow: vec![],
            allow_rethrowing: true,
            allow_throwing_any: true,
            allow_throwing_unknown: true,
        }
    }
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Disallows `throw` with a value that is not an `Error`.
    ///
    /// ### Why is this bad?
    ///
    /// Only an `Error` knows where it comes from, and code that catches it expects a `message`.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```ts
    /// throw 'Something went wrong';
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```ts
    /// throw new Error('Something went wrong');
    /// ```
    OnlyThrowError,
    typescript,
    pedantic,
    types,
    config = Config,
    version = "1.100.0",
    short_description = "Disallow throwing non-`Error` values as exceptions.",
);

impl Rule for OnlyThrowError {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::error::Error> {
        serde_json::from_value::<DefaultRuleConfig<Self>>(value).map(DefaultRuleConfig::into_inner)
    }

    fn to_configuration(&self) -> Option<Result<serde_json::Value, serde_json::Error>> {
        Some(serde_json::to_value(&self.0))
    }

    fn run<'a>(&self, node: &AstNode<'a>, ctx: &LintContext<'a>) {
        let AstKind::ThrowStatement(statement) = node.kind() else { return };
        let argument = unparenthesized(&statement.argument);
        if self.0.allow_rethrowing && is_rethrown_error(argument, ctx) {
            return;
        }
        let types = ctx.types();
        let ty = types.type_of(argument);
        if type_matches_some_specifier(types, ty, &self.0.allow) {
            return;
        }
        let message = if is_type_flag_set(ty, TypeFlags::Undefined) {
            "Do not throw undefined."
        } else {
            if self.0.allow_throwing_any && is_type_any_type(ty)
                || self.0.allow_throwing_unknown && is_type_unknown_type(ty)
                || is_error_like(types.program, &mut types.checker(), ty)
            {
                return;
            }
            "Expected an error object to be thrown."
        };
        ctx.diagnostic(OxcDiagnostic::warn(message).with_label(argument.span()));
    }
}

/// Whether the value comes from a `catch` clause, or from a rejected promise.
fn is_rethrown_error<'a>(expression: &'a Expression<'a>, ctx: &LintContext<'a>) -> bool {
    let Expression::Identifier(name) = expression else { return false };
    let scopes = ctx.scope_manager();
    let scope = scopes.scope_of(name.node_id.get(), ctx);
    let Some(variable) = scopes.variable_by_name(scope, name.name.as_str()) else { return false };
    let definitions = &scopes.variables[variable].defs;
    let values = definitions.iter().filter(|it| it.kind != DefinitionKind::Type).count();
    let Some(definition) = definitions.first().filter(|_| values == 1) else { return false };
    if definition.kind == DefinitionKind::CatchClause {
        return true;
    }
    let AstKind::ArrowFunctionExpression(arrow) = ctx.nodes().kind(definition.node) else {
        return false;
    };
    let is_first_parameter = arrow.params.items.first().is_some_and(|parameter| {
        parameter.initializer.is_none()
            && parameter
                .pattern
                .get_binding_identifier()
                .is_some_and(|it| it.span.start == definition.name.start)
    });
    if !is_first_parameter {
        return false;
    }
    let AstKind::CallExpression(call) = estree_nodes::parent(definition.node, ctx).kind() else {
        return false;
    };
    let handler = parse_promise_call(call, "catch", ctx)
        .map(|it| (it.object, it.arguments.first().copied()))
        .or_else(|| {
            parse_promise_call(call, "then", ctx)
                .map(|it| (it.object, it.arguments.get(1).copied()))
        });
    let Some((object, Some(handler))) = handler else { return false };
    let types = ctx.types();
    let ty = types.type_of(object);
    is_same_expression(handler, definition.node)
        && is_thenable_type(&mut types.checker(), types.ts_expression(object), ty)
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<OnlyThrowError>();
}
