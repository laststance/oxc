use schemars::JsonSchema;
use serde::Deserialize;

use oxc_ast::{
    AstKind,
    ast::{MethodDefinitionKind, ObjectMethodKind, PropertyKey},
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_macros::declare_oxc_lint;

use crate::{
    AstNode,
    context::LintContext,
    eslint_parity::utils::{
        ast_utils::{
            function_head_span, get_function_name_with_kind, get_static_property_name,
            is_property_descriptor,
        },
        code_path::{CodePathRule, CurrentPath, analyze_code_paths},
        estree_nodes::{is_function, parent},
    },
    rule::{DefaultRuleConfig, Rule},
};

#[derive(Debug, Default, Clone)]
pub struct GetterReturn(Box<Config>);

#[derive(Debug, Default, Clone, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
struct Config {
    /// Allows `return;` without a value.
    allow_implicit: bool,
}

declare_oxc_lint!(
    /// ### What it does
    ///
    /// Requires every path through a getter to return a value.
    ///
    /// ### Why is this bad?
    ///
    /// A getter without a value gives `undefined`, which is almost always a mistake.
    ///
    /// ### Examples
    ///
    /// Examples of **incorrect** code for this rule:
    /// ```js
    /// class P {
    ///   get name() {
    ///     if (this.full) {
    ///       return this.full;
    ///     }
    ///   }
    /// }
    /// ```
    ///
    /// Examples of **correct** code for this rule:
    /// ```js
    /// class P {
    ///   get name() {
    ///     return this.full;
    ///   }
    /// }
    /// ```
    GetterReturn,
    eslint,
    suspicious,
    tokens,
    config = Config,
    version = "1.100.0",
    short_description = "Enforce `return` statements in getters.",
);

/// Whether the node is the function of a getter, which has to return a value.
fn is_getter<'a>(node: AstKind<'a>, ctx: &LintContext<'a>) -> bool {
    let has_block = match node {
        AstKind::Function(function) => function.is_expression() && function.body.is_some(),
        AstKind::ArrowFunctionExpression(arrow) => !arrow.body.is_expression(),
        _ => false,
    };
    if !has_block {
        return false;
    }
    let around = parent(node.node_id(), ctx);
    let key: &PropertyKey = match around.kind() {
        AstKind::MethodDefinition(method) => return method.kind == MethodDefinitionKind::Get,
        AstKind::ObjectMethodProperty(method) if method.kind == ObjectMethodKind::Get => {
            return true;
        }
        AstKind::ObjectMethodProperty(method) => &method.key,
        AstKind::ObjectProperty(property) => &property.key,
        _ => return false,
    };
    // `get` in a property descriptor is a getter too
    if get_static_property_name(key).is_none_or(|name| name != "get") {
        return false;
    }
    let object = parent(around.id(), ctx);
    matches!(object.kind(), AstKind::ObjectExpression(_)) && is_property_descriptor(object, ctx)
}

/// What the checker knows about the code path it is in.
struct FunctionInfo<'a> {
    node: AstKind<'a>,
    is_getter: bool,
    has_return: bool,
}

struct Checker<'c, 'a> {
    allow_implicit: bool,
    functions: Vec<FunctionInfo<'a>>,
    ctx: &'c LintContext<'a>,
}

impl<'a> Checker<'_, 'a> {
    /// The node behind a kind that the code path walk hands out.
    fn node(&self, kind: AstKind<'a>) -> &AstNode<'a> {
        self.ctx.nodes().get_node(kind.node_id())
    }
}

impl<'a> CodePathRule<'a> for Checker<'_, 'a> {
    fn on_code_path_start(&mut self, node: AstKind<'a>) {
        let is_getter = is_getter(node, self.ctx);
        self.functions.push(FunctionInfo { node, is_getter, has_return: false });
    }

    fn on_code_path_end(&mut self) {
        self.functions.pop();
    }

    fn enter_node(&mut self, node: AstKind<'a>, _path: &CurrentPath<'_>) {
        let AstKind::ReturnStatement(statement) = node else { return };
        let Some(function) = self.functions.last_mut() else { return };
        if !function.is_getter {
            return;
        }
        function.has_return = true;
        if !self.allow_implicit && statement.argument.is_none() {
            let function = function.node;
            let name = get_function_name_with_kind(self.node(function), self.ctx);
            self.ctx.diagnostic(
                OxcDiagnostic::warn(format!("Expected to return a value in {name}."))
                    .with_label(statement.span),
            );
        }
    }

    fn leave_node(&mut self, node: AstKind<'a>, path: &CurrentPath<'_>) {
        // Only functions in an expression can be getters
        if !is_function(node) || matches!(node, AstKind::Function(it) if !it.is_expression()) {
            return;
        }
        let Some(function) = self.functions.last() else { return };
        if !function.is_getter || !path.is_reachable() {
            return;
        }
        let name = get_function_name_with_kind(self.node(function.node), self.ctx);
        let message = if function.has_return {
            format!("Expected {name} to always return a value.")
        } else {
            format!("Expected to return a value in {name}.")
        };
        let span = function_head_span(self.node(node), self.ctx);
        self.ctx.diagnostic(OxcDiagnostic::warn(message).with_label(span));
    }
}

impl Rule for GetterReturn {
    fn from_configuration(value: serde_json::Value) -> Result<Self, serde_json::Error> {
        serde_json::from_value::<DefaultRuleConfig<Config>>(value)
            .map(|config| Self(Box::new(config.into_inner())))
    }

    fn run_once(&self, ctx: &LintContext) {
        // The code paths are only worth building for a file with a getter
        if !ctx.nodes().iter().any(|node| is_getter(node.kind(), ctx)) {
            return;
        }
        let mut checker = Checker { allow_implicit: self.0.allow_implicit, functions: vec![], ctx };
        analyze_code_paths(ctx.nodes().program(), &mut checker);
    }
}

#[test]
fn test() {
    crate::eslint_parity::tests::test_recorded_cases::<GetterReturn>();
}
